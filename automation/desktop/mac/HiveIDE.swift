import AppKit
import ApplicationServices
import AVFoundation
import ScreenCaptureKit
import EventKit
import Foundation
import SafariServices
import SwiftUI
import UniformTypeIdentifiers
import WebKit

// MARK: - EventKit Helper (`HiveIDE apple <json>`)

func runAppleEventKit(_ raw: String) {
    let req = (try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]) ?? [:]
    let act = (req["action"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let store = EKEventStore(), iso = ISO8601DateFormatter(), isoF = ISO8601DateFormatter()
    isoF.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    func emit(_ o: [String: Any]) { if let d = try? JSONSerialization.data(withJSONObject: o) { print(String(decoding: d, as: UTF8.self)) } }
    func s(_ k: String) -> String { (req[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    func dt(_ k: String) -> Date? { let t = s(k); return t.isEmpty ? nil : (isoF.date(from: t) ?? iso.date(from: t) ?? iso.date(from: t + "T09:00:00Z")) }
    func cal(_ e: EKEntityType, _ k: String) -> EKCalendar? { let w = s(k).lowercased(); return w.isEmpty ? nil : store.calendars(for: e).first { $0.title.lowercased() == w } }
    func fetchRem(_ cs: [EKCalendar]?) -> [EKReminder] {
        let sem = DispatchSemaphore(value: 0); var out: [EKReminder] = []
        store.fetchReminders(matching: store.predicateForReminders(in: cs)) { out = $0 ?? []; sem.signal() }
        _ = sem.wait(timeout: .now() + 15); return out
    }
    let isEv = act.contains("event"), ent: EKEntityType = isEv ? .event : .reminder
    let authSt = EKEventStore.authorizationStatus(for: ent)
    if authSt != .fullAccess {
        if authSt == .denied || authSt == .restricted { emit(["error": "macOS denied \(isEv ? "Calendars" : "Reminders") access."]); return }
        let sem = DispatchSemaphore(value: 0); var ok = false, msg = ""
        let cb: (Bool, Error?) -> Void = { g, e in ok = g; msg = e?.localizedDescription ?? ""; sem.signal() }
        if isEv { store.requestFullAccessToEvents(completion: cb) } else { store.requestFullAccessToReminders(completion: cb) }
        _ = sem.wait(timeout: .now() + 25)
        if !ok { emit(["error": msg.isEmpty ? "Permission denied." : msg]); return }
    }
    let lim = max(1, min((req["limit"] as? Int) ?? 50, 100))
    do {
        switch act {
        case "list_reminders":
            let inc = (req["include_completed"] as? Bool) ?? false
            let items: [[String: Any]] = fetchRem(cal(.reminder, "list").map { [$0] }).compactMap { r in
                guard inc || !r.isCompleted else { return nil }
                let due = r.dueDateComponents.flatMap { Calendar.current.date(from: $0) }.map { iso.string(from: $0) } ?? ""
                return ["external_id": r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier, "title": r.title ?? "", "list": r.calendar.title, "due": due, "completed": r.isCompleted, "priority": r.priority, "notes": String((r.notes ?? "").prefix(300))]
            }.prefix(lim).map { $0 }
            emit(["ok": true, "count": items.count, "reminders": items])
        case "create_reminder":
            guard !s("title").isEmpty, let c = cal(.reminder, "list") ?? store.defaultCalendarForNewReminders() else { emit(["error": "Missing title or list."]); return }
            let r = EKReminder(eventStore: store); r.title = s("title"); r.calendar = c
            if let n = req["notes"] as? String { r.notes = n }
            if let p = req["priority"] as? Int { r.priority = p }
            if !s("due").isEmpty {
                guard let d = dt("due") else { emit(["error": "Invalid due date."]); return }
                r.dueDateComponents = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: d)
            }
            try store.save(r, commit: true)
            emit(["ok": true, "external_id": r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier, "title": r.title ?? "", "list": c.title])
        case "complete_reminder", "delete_reminder":
            let wid = s("external_id"), wt = s("title").lowercased()
            let hits = fetchRem(nil).filter { r in wid.isEmpty ? (r.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == wt : (r.calendarItemExternalIdentifier == wid || r.calendarItemIdentifier == wid) }
            guard let r = hits.first else { emit(["error": "Reminder not found."]); return }
            if hits.count > 1 && wid.isEmpty { emit(["error": "Multiple matches; pass external_id."]); return }
            let ext = r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier
            if act == "delete_reminder" { try store.remove(r, commit: true); emit(["ok": true, "deleted": ext]) }
            else { r.isCompleted = (req["completed"] as? Bool) ?? true; try store.save(r, commit: true); emit(["ok": true, "external_id": ext, "completed": r.isCompleted]) }
        case "list_events":
            let st = dt("start") ?? Date(), en = dt("end") ?? st.addingTimeInterval(7 * 86400)
            let evs = store.events(matching: store.predicateForEvents(withStart: st, end: en, calendars: cal(.event, "calendar").map { [$0] })).prefix(lim).map { e -> [String: Any] in
                ["external_id": e.calendarItemExternalIdentifier ?? e.eventIdentifier ?? "", "title": e.title ?? "", "calendar": e.calendar.title, "start": iso.string(from: e.startDate), "end": iso.string(from: e.endDate), "all_day": e.isAllDay, "location": e.location ?? "", "notes": String((e.notes ?? "").prefix(300))]
            }
            emit(["ok": true, "count": evs.count, "events": Array(evs)])
        case "create_event":
            guard !s("title").isEmpty, let st = dt("start"), let en = dt("end"), let c = cal(.event, "calendar") ?? store.defaultCalendarForNewEvents else { emit(["error": "Missing title/start/end/calendar."]); return }
            let e = EKEvent(eventStore: store); e.title = s("title"); e.startDate = st; e.endDate = en; e.isAllDay = (req["all_day"] as? Bool) ?? false; e.calendar = c
            if let l = req["location"] as? String { e.location = l }
            if let n = req["notes"] as? String { e.notes = n }
            try store.save(e, span: .thisEvent, commit: true)
            emit(["ok": true, "external_id": e.calendarItemExternalIdentifier ?? e.eventIdentifier ?? "", "title": e.title ?? "", "calendar": c.title])
        case "delete_event":
            let wid = s("external_id")
            guard let e = store.event(withIdentifier: wid) ?? (store.calendarItems(withExternalIdentifier: wid).first as? EKEvent) else { emit(["error": "Event not found."]); return }
            try store.remove(e, span: .thisEvent, commit: true); emit(["ok": true, "deleted": wid])
        default: emit(["error": "Unsupported action: \(act)"])
        }
    } catch { emit(["error": error.localizedDescription]) }
}

// MARK: - Models & Store

struct ProviderInfo: Identifiable {
    let id, label: String
    var installed = true, signedIn = false, isDefault = false
    var defaultModel = "", defaultEffort = ""
    var detail = "", loginUrl = "", loginCode = "", loginError = ""
    var needsCode = false, pending = false
}
struct ChatEntry: Identifiable, Equatable { let id: Int; var who, text: String; var task = 0; var tag = ""; var detail = "" }
struct ProjectItem: Identifiable, Equatable { var id: String { slug }; let slug, title, path: String }
private func hiveTriggerLabel(_ raw: String) -> String {
    switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
    case "pre_tool", "pretooluse", "before_edit": return "before edit"
    case "on_prompt", "userpromptsubmit", "prompt": return "on prompt"
    case "before_commit", "pre_commit": return "before commit"
    case "after_compact", "precompact": return "after compact"
    case "session_start", "sessionstart": return "session start"
    case let s: return s.replacingOccurrences(of: "_", with: " ")
    }
}
struct TaskItem: Identifiable, Equatable {
    let id: Int; let title: String; var status: String; let project, need: String; var updated: Int64
    var why = "", quote = "", outcome = "", progress = "", lastLog = "", lastLogWho = "", mode = ""
    var hasView = false, viewRev: Int64 = 0
    var agentId = 0, agentRole = "", agentKind = "", agentName = ""
    var toolCalls = 0, toolErrors = 0
    var checksPassed = 0, checksFailed = 0, diffStat = "", contextInjectTrigger = "", contextInjectNote = "", contextInjectRules: [Int] = []
    var needsSummary: String {
        let parts = [why, need].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard let first = parts.first else { return "" }
        if parts.count > 1 && !parts[1].localizedCaseInsensitiveContains(first.prefix(24)) { return "\(first) — \(parts[1])" }
        return first
    }
    // Who started it: an outside coding harness (never "Orchestrator"), a Direct session, or Orchestrator.
    var sourceLabel: String {
        let name = agentName.lowercased()
        let harness = [("antigravity", "Antigravity"), ("claude", "Claude Code"), ("codex", "Codex"), ("cursor", "Cursor"), ("gemini", "Gemini CLI")].first { name.hasPrefix($0.0) }?.1
        if agentRole == "external" || mode == "external" || (agentRole != "worker" && name.contains(":") && harness != nil) { return harness ?? "External" }
        return mode == "direct" ? "Direct" : "Orchestrator"
    }
    var harness: String { ["Orchestrator", "Direct"].contains(sourceLabel) ? "Hive" : sourceLabel }
    // The conversation it belongs to: tasks sharing an agent (or an outside harness session) are one session.
    var sessionKey: String? {
        if agentRole == "external" && !agentName.isEmpty { return "x:\(agentName)" }
        return agentId > 0 ? "a\(agentId)" : mode == "direct" ? "t\(id)" : nil
    }
    var groupKey: String { sessionKey ?? "t\(id)" }
    var receipt: String { toolCalls > 0 ? "\(toolCalls) tool\(toolCalls == 1 ? "" : "s") · \(toolErrors) error\(toolErrors == 1 ? "" : "s")" : "" }
    var proofStrip: (line: String, help: String) {
        var parts: [String] = [], help: [String] = []
        if toolCalls > 0 {
            let err = toolErrors > 0 ? " (\(toolErrors) error\(toolErrors == 1 ? "" : "s"))" : ""
            let s = "\(toolCalls) tool\(toolCalls == 1 ? "" : "s")\(err)"
            parts.append(s); help.append(s)
        }
        if checksPassed > 0 || checksFailed > 0 {
            if checksPassed > 0 && checksFailed > 0 {
                parts.append("\(checksPassed) check\(checksPassed == 1 ? "" : "s") passed · \(checksFailed) failed")
                help.append("Checks: \(checksPassed) passed, \(checksFailed) failed")
            } else if checksPassed > 0 {
                let s = "\(checksPassed) check\(checksPassed == 1 ? "" : "s") passed"
                parts.append(s); help.append("Checks: \(checksPassed) passed")
            } else {
                let s = "\(checksFailed) check\(checksFailed == 1 ? "" : "s") failed"
                parts.append(s); help.append("Checks: \(checksFailed) failed")
            }
        }
        let diff = diffStat.trimmingCharacters(in: .whitespacesAndNewlines)
        if !diff.isEmpty {
            parts.append(diff.components(separatedBy: " across ").first ?? diff)
            help.append("Diff: \(diff)")
        }
        let trig = hiveTriggerLabel(contextInjectTrigger)
        let note = contextInjectNote.trimmingCharacters(in: .whitespacesAndNewlines)
        if !contextInjectRules.isEmpty {
            parts.append("\(contextInjectRules.count) rule\(contextInjectRules.count == 1 ? "" : "s") injected" + (trig.isEmpty ? "" : " (\(trig))"))
            let ids = contextInjectRules.map { "R\($0)" }.joined(separator: ", ")
            help.append("Injected rules: \(ids)" + (trig.isEmpty ? "" : " (\(trig))"))
        } else if !trig.isEmpty {
            parts.append("context injected (\(trig))")
            help.append("Trigger: \(trig)")
        } else if !note.isEmpty {
            parts.append(note)
        }
        if !note.isEmpty { help.append(note) }
        return (parts.joined(separator: " · "), help.joined(separator: "\n"))
    }
}
struct ApprovalItem: Identifiable, Equatable {
    let id: String; let taskId: Int; let tool, action, summary, targetApp, targetUrl, status: String
    let taskTitle: String, detail: String?
    var rescue: Bool { tool == "human_rescue" }
}
struct ObjectItem: Identifiable, Equatable {
    let id: Int; let kind, scope, status, title, summary: String; let hasView: Bool
    let text: String, taskId, requestId: Int, updated: Int64   // a note's own words and the agent it was handed to
    init(_ r: [String: Any]) {
        let data = r["data"] as? [String: Any] ?? [:], number = { (v: Any?) in (v as? NSNumber)?.intValue ?? 0 }
        id = number(r["id"]); kind = r["kind"] as? String ?? ""; scope = r["scope"] as? String ?? ""; status = r["status"] as? String ?? "open"
        title = r["title"] as? String ?? ""; hasView = (r["has_view"] as? NSNumber)?.boolValue ?? false
        summary = data.sorted { $0.key < $1.key }.prefix(5).map { "\($0.key): \($0.value)" }.joined(separator: " · ")
        text = data["text"] as? String ?? title; taskId = number(data["task_id"]); requestId = number(data["request_id"])
        updated = (r["updated"] as? NSNumber)?.int64Value ?? 0
    }
}
struct ObjectKindCount: Identifiable, Equatable { var id: String { kind }; let kind: String; let count: Int }
struct RuleItem: Identifiable, Equatable {
    let id: Int; let text, scope, code: String
    var checkCmd = "", whenJson = ""; var hits = 0, fails = 0
    var isExtension: Bool { !code.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var triggers: [String] {
        var out: [String] = []
        let add: (String) -> Void = { s in if !s.isEmpty && !out.contains(s) { out.append(s) } }
        if !checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { add("check script") }
        let raw = whenJson.trimmingCharacters(in: .whitespacesAndNewlines)
        if !raw.isEmpty {
            let before = out.count
            if let data = raw.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                if let ev = obj["event"] as? String {
                    for p in ev.split(separator: "|") {
                        let t = p.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !t.isEmpty && t != "*" { add(hiveTriggerLabel(t)) }
                    }
                }
                if let g = (obj["path_glob"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !g.isEmpty && g != "*" {
                    add("path: \(g)")
                }
                if let kws = obj["keywords"] as? [String] {
                    let clean = kws.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
                    if !clean.isEmpty { add("kw: " + clean.prefix(2).joined(separator: ", ") + (clean.count > 2 ? " +\(clean.count - 2)" : "")) }
                }
                if out.count == before && obj.keys.contains(where: { !["event", "path_glob", "keywords"].contains($0) }) { add("triggered") }
            } else {
                add("triggered")
            }
        }
        if out.isEmpty && !isExtension { add("always") }
        return out
    }
}
struct NodeItem: Identifiable, Equatable { let id, name, kind: String; let seen: Int64 }
struct Fact: Identifiable, Equatable { let id: Int; let section, key, value: String }
// An installed app or a Marketplace entry: the server gives both the same shape.
struct AppItem: Identifiable, Equatable {
    var id: String { slug }
    let slug, title, description, kind: String, engines: [String], tweakable: Bool, votes: Int
    init(_ r: [String: Any]) {
        slug = r["slug"] as? String ?? ""; title = r["title"] as? String ?? ""; description = r["description"] as? String ?? ""
        kind = r["kind"] as? String ?? "addon"; engines = r["oss_engines"] as? [String] ?? []
        tweakable = r["tweakable"] as? Bool ?? true; votes = (r["votes"] as? NSNumber)?.intValue ?? 0
    }
    var name: String { title.isEmpty ? slug : title }
    var tags: [String] { (kind == "interface" ? ["Interface"] : []) + engines }
}
struct HarnessItem: Identifiable, Equatable { let id, name: String; let installed, mcp, hooks: Bool }
enum Page { case chat, agents, rules, knowledge, apps, devices, accounts }

@MainActor
final class IdeStore: ObservableObject {
    static let shared = IdeStore()
    nonisolated static let pending: Set<String> = ["open", "queued", "idle"]
    nonisolated static let active: Set<String> = ["working", "open", "queued", "idle"]
    nonisolated static let hidden: Set<String> = ["orchestrator input", "session configuration", "tool result", "monitor"]
    @Published var searching = false
    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var nodes: [NodeItem] = []
    @Published var now: Int64 = 0
    @Published var planning = false
    @Published var planningFolders: Set<String> = []
    @Published var rules: [RuleItem] = []
    @Published var facts: [Fact] = []
    @Published var objects: [ObjectItem] = []
    @Published var notes: [ObjectItem] = []     // Idea Space: the owner's own notes (objects of kind "note")
    @Published var idea = ""
    @Published var objectKinds: [ObjectKindCount] = []
    @Published var apps: [AppItem] = []
    @Published var market: [AppItem]? = nil
    @Published var harnesses: [HarnessItem] = []
    @Published var deferredApprovals: Set<String> = []
    @Published var approvals: [ApprovalItem] = [] { didSet { if approvals != oldValue { ApprovalHUD.shared.update(approvals) } } }
    @Published var buildNote = ""
    @Published var buildChanges: [String] = []
    private var attachedPath = ""
    @Published private var localSessions: [Int: LocalSession] = [:]
    var local: LocalSession? { selectedChat.flatMap { localSessions[$0] } }
    @Published var direct = false      // writing the first message of a new Direct Session
    @Published var dashboard = true    // Home defaults to Live Objective Board; objectives default to Persistent Dashboard
    @Published var page = Page.chat
    @Published var providers: [ProviderInfo] = [
        .init(id: "codex", label: "Codex", detail: "Checking…"),
        .init(id: "claude", label: "Claude Code", detail: "Checking…"),
        .init(id: "antigravity", label: "Antigravity", detail: "Checking…"),
    ]
    @Published var authCodes: [String: String] = [:]
    @Published var input = ""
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
    @Published var rightTab = 0
    @Published var showRight = false
    @Published var showTerm = false
    @Published var log: [ChatEntry] = []
    @Published var hasOlder = false
    @Published var loadingOlder = false
    @Published var latestRowId = 0
    @Published var ownerSendRevision = 0
    @Published var reinstalling = false
    @Published var reinstallResult = ""       // what the last Reinstall did, kept in its card until the next one
    @Published var reinstallFailed = false
    @Published var connectingHarnesses = false
    @Published var connectResult = ""         // what the last Connect did, shown beside the button on Devices and Accounts
    @Published var connectFailed = false
    @Published var pairTicket = ""
    @Published var composer = ""
    @Published var statusNote = ""
    @Published var gitBranch = ""
    @Published var gitChanges: [(String, String)] = []
    @Published var selectedChange: String? = nil
    @Published var diffText = ""
    @Published var files: [String] = []
    @Published var selectedFile: String? = nil
    @Published var filePreview = ""
    @Published var commitMsg = ""
    @Published var termInput = ""
    @Published var termLog = ""
    @Published var ruleInput = ""
    @Published var showBranchSheet = false
    @Published var branchInput = ""
    @Published var ruleCheck = ""
    // Whether Hive Server answers (from /api/state and the daemon's ~/.config/hive/status.json), and macOS permission resets.
    @Published var serverOnline = true
    @Published var connectionError = ""
    @Published var serverAddress = ""
    @Published var tccStale = false
    @Published var tccMissing = false
    @Published var tccDismissed = false
    @Published var startingLocal = false

    private var timer: Timer?
    private var stateFailures = 0
    private var lastFailure = ""
    private var appBuild = 0
    private var privacyPane = "Privacy_Accessibility"
    fileprivate private(set) var loginPath: String
    private var pollingState = false
    private var pollingProviders = false
    private var pollingChat: Int?? = nil
    private var rawRows: [[String: Any]] = []
    private var rawTarget: Int? = nil
    private var rawActive = false
    private struct PendingMessage { let id: Int; let target: Int?; let folder: String; let text: String; var sent = false }
    private var pendingMessages: [PendingMessage] = []
    private var nextPendingId = -1

    private let defaults: UserDefaults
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
        guard startPolling else { return }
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
        refreshState(); refreshChat(); refreshWorkspace()
        timer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            guard let me = self else { return }
            Task { @MainActor in me.refreshState(); me.refreshChat(); if me.inFolder { me.refreshWorkspace() } }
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

    // One of Hive's small JSON files in ~/.config/hive (node, status, …); empty when missing.
    nonisolated static func config(_ name: String) -> [String: Any] {
        guard let d = try? Data(contentsOf: URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/\(name).json")),
              let j = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else { return [:] }
        return j
    }

    // Where this Mac reaches Hive (the local server, or this node's P2P door) and the token that opens it.
    var node: (base: String, token: String)? {
        let j = Self.config("node")
        guard let srv = j["server"] as? String, let tok = j["token"] as? String else { return nil }
        return (srv.hasPrefix("http://127.0.0.1:8790") ? "http://127.0.0.1:8790" : "http://127.0.0.1:8791", tok)
    }

    private func request(_ method: String, _ path: String, timeout: TimeInterval) -> URLRequest? {
        guard let n = node, let url = URL(string: n.base + path) else { return nil }
        var req = URLRequest(url: url, timeoutInterval: timeout)
        req.httpMethod = method; req.setValue("Bearer \(n.token)", forHTTPHeaderField: "Authorization")
        return req
    }

    func apiData(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15) async -> Data? {
        guard var req = request(method, path, timeout: timeout) else { lastFailure = "This Mac isn’t set up with a Hive Server yet."; return nil }
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = try? JSONSerialization.data(withJSONObject: body) }
        let data: Data, resp: URLResponse
        do { (data, resp) = try await URLSession.shared.data(for: req) } catch { lastFailure = error.localizedDescription; return nil }
        let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
        let obj = try? JSONSerialization.jsonObject(with: data)
        if code == 200 { return data }
        let err = (obj as? [String: Any])?["error"] as? String ?? ""
        lastFailure = err.isEmpty ? "Hive Server answered \(code)." : err
        if !err.isEmpty { flash(err) }
        return nil
    }

    func api(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15) async -> Any? {
        guard let data = await apiData(method, path, body: body, timeout: timeout) else { return nil }
        return try? JSONSerialization.jsonObject(with: data)
    }

    func refreshAll() { refreshProviders(); refreshState(); refreshChat(); refreshWorkspace() }

    private func applyAccounts(_ v: Any?) {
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
            if let v = state {
                if let ps = v["projects"] as? [[String: Any]] {
                    let next = ps.map { ProjectItem(slug: $0["slug"] as? String ?? "", title: ($0["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? ($0["slug"] as? String ?? ""), path: $0["path"] as? String ?? "") }
                    if next != projects { projects = next }
                }
                if let ts = v["tasks"] as? [[String: Any]] {
                    let next = ts.map { r in
                        func summary(_ key: String) -> String { Self.summary(r[key] as? String ?? "") }
                        let ci = (r["context_inject"] as? [String: Any])
                            ?? ((r["context_inject"] as? String).flatMap { $0.data(using: .utf8) }.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] })
                            ?? [:]
                        let ciRules = (ci["rule_ids"] as? [Any])?.compactMap { ($0 as? NSNumber)?.intValue }.filter { $0 > 0 } ?? []
                        return TaskItem(
                            id: r["id"] as? Int ?? 0, title: r["title"] as? String ?? "",
                            status: r["status"] as? String ?? "", project: r["project"] as? String ?? "",
                            need: summary("need"), updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                            why: summary("why"), quote: summary("quote"), outcome: summary("outcome"),
                            progress: summary("progress"), lastLog: ["tool-item", "command"].contains(r["last_log_who"] as? String ?? "") ? "" : summary("last_log"),
                            lastLogWho: r["last_log_who"] as? String ?? "", mode: r["mode"] as? String ?? "",
                            hasView: (r["has_view"] as? NSNumber)?.boolValue ?? false, viewRev: (r["view_rev"] as? NSNumber)?.int64Value ?? 0,
                            agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0, agentRole: r["agent_role"] as? String ?? "",
                            agentKind: r["agent_kind"] as? String ?? "", agentName: r["agent_name"] as? String ?? "",
                            toolCalls: (r["tool_calls"] as? NSNumber)?.intValue ?? 0, toolErrors: (r["tool_errors"] as? NSNumber)?.intValue ?? 0,
                            checksPassed: (r["checks_passed"] as? NSNumber)?.intValue ?? 0, checksFailed: (r["checks_failed"] as? NSNumber)?.intValue ?? 0,
                            diffStat: (r["diff_stat"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                            contextInjectTrigger: ci["trigger"] as? String ?? "", contextInjectNote: ci["note"] as? String ?? "", contextInjectRules: ciRules
                        )
                    }
                    if next != tasks { tasks = next }
                    MacControlIndicator.shared.refreshDialogue()
                }
                if let rows = v["approvals"] as? [[String: Any]] {
                    let text = { (r: [String: Any], k: String) -> String in r[k] as? String ?? "" }
                    let next = rows.map { r in
                        ApprovalItem(id: text(r, "id"), taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, tool: text(r, "tool"), action: text(r, "action"),
                                     summary: text(r, "summary"), targetApp: text(r, "target_app"), targetUrl: text(r, "target_url"), status: text(r, "status"),
                                     taskTitle: text(r, "task_title"), detail: r["detail"] as? String)
                    }.filter { $0.status == "pending" }
                    if next != approvals { approvals = next }
                }
                if let rows = v["objects"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init)
                    if next != objects { objects = next }
                }
                if let rows = v["notes"] as? [[String: Any]] {
                    let next = rows.map(ObjectItem.init)
                    if next != notes { notes = next }
                }
                if let rows = v["object_kinds"] as? [[String: Any]] {
                    let next = rows.map { ObjectKindCount(kind: $0["kind"] as? String ?? "", count: ($0["count"] as? NSNumber)?.intValue ?? 0) }.filter { !$0.kind.isEmpty }
                    if next != objectKinds { objectKinds = next }
                }
                if let rows = v["apps"] as? [[String: Any]] {
                    let next = rows.map(AppItem.init)
                    if next != apps { apps = next }
                }
                if let ns = v["nodes"] as? [[String: Any]] {
                    let next = ns.map { NodeItem(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", kind: $0["kind"] as? String ?? "", seen: ($0["seen"] as? NSNumber)?.int64Value ?? 0) }
                    if next != nodes { nodes = next }
                }
                let nextPlanning = (v["planning"] as? Bool) ?? false
                if nextPlanning != planning { planning = nextPlanning }
                let nextPlanningFolders = Set((v["planning_folders"] as? [String]) ?? [])
                if nextPlanningFolders != planningFolders { planningFolders = nextPlanningFolders }
                now = (v["now"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000)
            }
            if page == .rules || searching, let rs = await api("GET", "/api/rules") as? [[String: Any]] {
                let next = rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map { RuleItem(id: $0["id"] as? Int ?? 0, text: $0["text"] as? String ?? "", scope: $0["scope"] as? String ?? "", code: $0["code"] as? String ?? "", checkCmd: $0["check_cmd"] as? String ?? "", whenJson: $0["when_json"] as? String ?? "", hits: ($0["hits"] as? NSNumber)?.intValue ?? 0, fails: ($0["fails"] as? NSNumber)?.intValue ?? 0) }
                if next != rules { rules = next }
            }
            if page == .knowledge || searching, let m = await api("GET", "/api/memory") as? [String: Any] {
                var next: [Fact] = []
                for (sec, title) in [("profile", "Facts"), ("contacts", "Contacts"), ("playbooks", "Playbooks")] {
                    for r in m[sec] as? [[String: Any]] ?? [] {
                        // Old ledger rows and the app's own saved model choice aren't knowledge.
                        if sec == "profile", let k = r["key"] as? String, k.hasPrefix("ledger:") || k == "chat.selection" { continue }
                        let text = { (k: String) -> String? in (r[k] as? String).flatMap { $0.isEmpty ? nil : $0 } }
                        let key: String = text("key")?.replacingOccurrences(of: "_", with: " ") ?? text("name") ?? text("title") ?? text("host") ?? ""
                        let value: String = text("value") ?? text("steps") ?? ["relation", "email", "phone", "org", "notes"].compactMap(text).joined(separator: " · ")
                        next.append(Fact(id: next.count, section: title, key: key, value: value))
                    }
                }
                if next != facts { facts = next }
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
        if (stateFailures < 2) != serverOnline { serverOnline = stateFailures < 2 }
        let address = (st["server"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? Self.config("node")["server"] as? String ?? ""
        if address != serverAddress { serverAddress = address }
        let daemonError = (st["online"] as? Bool) == false ? st["error"] as? String ?? "" : ""
        let error = ok ? "" : daemonError.isEmpty ? lastFailure : daemonError
        if error != connectionError { connectionError = error }
        let ax = st["tcc_ax"] as? Bool ?? true, screen = st["tcc_screen"] as? Bool ?? true, stale = st["tcc_stale"] as? Bool ?? false
        if stale != tccStale { tccStale = stale }
        if (!ax || !screen) != tccMissing { tccMissing = !ax || !screen }
        privacyPane = ax ? "Privacy_ScreenCapture" : "Privacy_Accessibility"
        appBuild = (st["app_mtime"] as? NSNumber)?.intValue ?? 0
        let dismissed = appBuild != 0 && defaults.integer(forKey: "tcc.dismissed") == appBuild
        if appBuild != 0 && dismissed != tccDismissed { tccDismissed = dismissed }
    }

    private func applyLog(target: Int?, folder: String) {
        var next = Self.entries(rawRows, inTask: target != nil)
        let pending = pendingMessages.filter { $0.target == target && $0.folder == folder }
        for p in pending { next.append(ChatEntry(id: p.id, who: "owner", text: p.text)) }
        if next != log { log = next }
        let newest = pending.last?.id ?? (rawRows.last?["id"] as? Int ?? next.count)
        if newest != latestRowId { latestRowId = newest }
    }

    private func resetRemoteChat() {
        rawRows = []; rawActive = false; rawTarget = nil; hasOlder = false; loadingOlder = false; latestRowId = 0; direct = false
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
        let after = (rawActive && rawTarget == target) ? (rawRows.last?["id"] as? Int ?? 0) : 0
        Task {
            defer { if let busy = pollingChat, busy == target { pollingChat = nil } }
            let got: [[String: Any]]? = if let tid = target {
                (await api("GET", "/api/tasks/\(tid)?session=1&after=\(after)") as? [String: Any])?["log"] as? [[String: Any]]
            } else if after > 0 {
                await api("GET", "/api/orchestrator?after=\(after)\(folderQuery)") as? [[String: Any]]
            } else {
                await api("GET", "/api/orchestrator?page=recent\(folderQuery)") as? [[String: Any]]
            }
            if let rows = got, selectedChat == target && chatFolder == folder && !direct {
                if !rawActive || rawTarget != target || after == 0 {
                    rawRows = rows; rawTarget = target; rawActive = true
                    hasOlder = target == nil && rows.count >= 25
                } else if !rows.isEmpty {
                    let seen = Set(rawRows.compactMap { $0["id"] as? Int })
                    rawRows.append(contentsOf: rows.filter { ($0["id"] as? Int).map { !seen.contains($0) } ?? true })
                }
                pendingMessages.removeAll { $0.sent && $0.target == target && $0.folder == folder }
                applyLog(target: target, folder: folder)
            }
        }
    }

    func loadOlder() {
        guard selectedChat == nil && hasOlder && !loadingOlder,
              let oldest = rawRows.first?["id"] as? Int, oldest > 0 else { return }
        let folder = chatFolder, folderQuery = chatFolderQuery
        loadingOlder = true
        Task {
            defer { loadingOlder = false }
            if let rows = await api("GET", "/api/orchestrator?page=recent&before=\(oldest)\(folderQuery)") as? [[String: Any]],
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

    var activeControlDialogue: String {
        guard let t = tasks.first(where: { $0.status == "working" }) else { return "" }
        let line = Self.liveActivity(who: t.lastLogWho, text: t.lastLog, progress: t.progress)
        return line.isEmpty ? t.title : line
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
            let text = raw.replacingOccurrences(of: "<!--[\\s\\S]*?-->", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            if hidden.contains(who) || text.isEmpty { continue }
            if ["progress", "agent", "done", "needs you"].contains(who) && text.hasPrefix("{") && summary(text).isEmpty { continue }
            // These worker summaries repeat the detailed done/needs message in the task chat.
            // Older summaries may also contain the entire task brief as their title.
            if inTask && who == "worker" && text.range(of: "^Task #\\d+ \\([\\s\\S]*\\) (?:needs owner|done):", options: .regularExpression) != nil { continue }
            let rowId = (row["id"] as? Int) ?? (out.count + 1)
            guard ["tool-item", "tool", "gate", "image", "command"].contains(who) else {
                var e = ChatEntry(id: rowId, who: who, text: text)
                if !inTask, let tid = row["task_id"] as? Int, tid > 0 {
                    let title = row["task_title"] as? String ?? "", lead = "Task #\(tid) (\(title)) "
                    if e.text.hasPrefix(lead) { e.text = String(e.text.dropFirst(lead.count)) }
                    if e.text.hasPrefix("done: ") { e.text = String(e.text.dropFirst(6)); e.who = "done" }
                    e.task = tid; e.tag = title.isEmpty ? "Task #\(tid)" : title
                }
                out.append(e); continue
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

    // Moving between chats and pages.
    func openHive() { openSession(nil) }
    func open(task id: Int) { openSession(id) }
    private func openSession(_ id: Int?, project: String = "", path: String = "") {
        page = .chat; selectedChat = id
        selectedProject = local?.task.project ?? project; attachedPath = local?.folder ?? path
        runTarget = attachedPath.isEmpty ? "all" : "local"
        showRight = false; showTerm = false; rightTab = 0; selectedChange = nil; selectedFile = nil
        gitChanges = []; diffText = ""; gitBranch = ""; files = []; termLog = ""; termInput = ""; commitMsg = ""
        resetRemoteChat(); direct = id == nil && inFolder; dashboard = !inFolder
        if let local { provider = local.provider; log = local.entries; latestRowId = log.count }
        if inFolder {
            if provider.isEmpty { provider = providers.first { localExecutable($0.id) != nil }?.id ?? "" }
            refreshWorkspace()
        }
        refreshChat()
    }
    // A note in the top bar that clears itself.
    private func flash(_ text: String) {
        statusNote = text
        Task { try? await Task.sleep(nanoseconds: 8_000_000_000); if statusNote == text { statusNote = "" } }
    }
    func newChat() { openHive() }
    func toggleChanges() { showRight.toggle(); if showRight { rightTab = 0; refreshWorkspace() } }
    @Published var searchResult = ""
    func show(_ p: Page, result: String = "") { searchResult = result; page = p; refreshState() }
    static func ago(_ now: Int64, _ at: Int64) -> String {
        let m = (now - at) / 60_000
        return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? "\(m)m" : m < 1440 ? "\(m / 60)h" : "\(m / 1440)d"
    }

    func refreshWorkspace() {
        guard inFolder, FileManager.default.fileExists(atPath: activeCwd) else { return }
        let cwd = activeCwd, pe = loginPath, sel = selectedChange, me = self
        Task.detached {
            let (_, stOut) = Self.runSync("/bin/sh", ["-c", "git status --porcelain=v1 -b 2>/dev/null || true"], cwd: cwd, pathEnv: pe)
            var br = ""; var ch: [(String, String)] = []
            for l in stOut.split(separator: "\n") {
                if l.hasPrefix("## ") { br = String(l.dropFirst(3)).components(separatedBy: "...").first ?? "" }
                else if l.count >= 4 { ch.append((String(l.prefix(2)).trimmingCharacters(in: .whitespaces), String(l.dropFirst(3)).trimmingCharacters(in: .whitespaces))) }
            }
            let dc = sel.map { "d=$(git diff --no-color HEAD -- '\($0.replacingOccurrences(of: "'", with: "'\\''"))' 2>/dev/null); [ -n \"$d\" ] && printf '%s' \"$d\" || sed -n '1,250p' '\($0.replacingOccurrences(of: "'", with: "'\\''"))' 2>/dev/null | sed 's/^/+ /'" } ?? "git diff --no-color | head -c 100000"
            let (_, diff) = Self.runSync("/bin/sh", ["-c", dc], cwd: cwd, pathEnv: pe)
            let (_, fls) = Self.runSync("/bin/sh", ["-c", "(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' | sed 's|^./||') | head -n 300"], cwd: cwd, pathEnv: pe)
            let (fBr, fCh, fFl) = (br, ch, fls.split(separator: "\n").map(String.init))
            await MainActor.run {
                guard me.inFolder, me.activeCwd == cwd, me.selectedChange == sel else { return }
                if !fCh.isEmpty && (!me.gitChanges.elementsEqual(fCh, by: ==) || me.diffText != diff) {
                    me.showRight = true; me.rightTab = 0
                }
                me.gitBranch = fBr; me.gitChanges = fCh; me.diffText = diff; me.files = fFl
            }
        }
    }

    func openFile(_ rel: String) {
        selectedFile = rel
        let full = (activeCwd as NSString).appendingPathComponent(rel), me = self
        Task.detached {
            let text = (try? String(contentsOfFile: full, encoding: .utf8)).map { String($0.prefix(60_000)) } ?? "(unreadable)"
            await MainActor.run { if me.selectedFile == rel { me.filePreview = text } }
        }
    }

    func addProjectFolder() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.prompt = "Attach"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let slug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        openSession(nil, project: slug, path: url.path)
    }

    func runGit(_ op: String, arg: String = "", create: Bool = false) {
        let q = { (x: String) in "'\(x.replacingOccurrences(of: "'", with: "'\\''"))'" }
        let cmd: String? = switch op {
        case "commit": arg.isEmpty ? nil : "git add -A && git commit -m \(q(arg))"
        case "push": "git push"; case "pull": "git pull --rebase"; case "pr": "gh pr create --draft --fill"
        case "revert": arg.isEmpty ? nil : "git checkout -- \(q(arg)) 2>/dev/null || rm -f \(q(arg))"
        case "checkout": arg.isEmpty ? nil : "git checkout \(create ? "-b " : "")\(q(arg))"
        default: nil
        }
        guard let cmd else { return }
        let cwd = activeCwd, pe = loginPath, me = self; statusNote = "\(op)…"
        Task.detached {
            let (ok, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.statusNote = ""; if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(90))) }; me.refreshWorkspace() }
        }
    }

    func runTerminalCommand() {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; if cmd == "clear" { termLog = ""; return }
        termLog += "$ \(cmd)\n"
        let cwd = activeCwd, pe = loginPath, me = self
        Task.detached {
            let (_, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.termLog += out + (out.hasSuffix("\n") ? "" : "\n"); me.refreshWorkspace() }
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

    nonisolated static var hiveBin: String { ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "/Applications/Hive.app/Contents/MacOS") + "/hive" }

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

    // Local threads use negative IDs. Server polls never replace their history or resume token.
    final class LocalSession {
        let folder, provider: String
        var task: TaskItem, entries: [ChatEntry] = [], sid: String?, process: Process?
        init(_ task: TaskItem, folder: String, provider: String) { self.task = task; self.folder = folder; self.provider = provider }

        func append(_ who: String, _ text: String) {
            guard !text.isEmpty else { return }
            entries.append(ChatEntry(id: entries.count + 1, who: who, text: text))
        }
        func consume(_ line: String) {
            typealias JSON = [String: Any]
            guard let v = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? JSON else { append("tool", line); return }
            let result = v["result"] as? JSON
            if let token = (v["thread_id"] ?? v["session_id"] ?? v["conversation_id"] ?? result?["conversation_id"]) as? String { sid = token }
            switch (v["type"] ?? v["event"]) as? String {
            case "item.completed":
                if let item = v["item"] as? JSON {
                    if let text = item["text"] as? String { append("hive", text) }
                    else { append("tool", (item["command"] ?? item["type"]) as? String ?? "") }
                }
            case "assistant":
                for block in (v["message"] as? JSON)?["content"] as? [JSON] ?? [] {
                    if let text = block["text"] as? String { append("hive", text) }
                    else if let name = block["name"] as? String { append("tool", name) }
                }
            case "step_update":
                if let delta = (v["step_update"] as? JSON)?["text_delta"] as? String {
                    if entries.last?.who == "hive" { entries[entries.count - 1].text += delta } else { append("hive", delta) }
                }
            case "result":
                if entries.last?.who != "hive" { append("hive", (result?["response"] ?? v["result"]) as? String ?? "") }
            case "error", "turn.failed": append("hive", (v["message"] ?? (v["error"] as? JSON)?["message"]) as? String ?? "CLI error")
            default: break
            }
        }
    }
    private func displayLocal(_ thread: LocalSession) {
        objectWillChange.send()
        if local === thread { log = thread.entries; latestRowId = log.count }
    }
    private func runLocal(_ exe: String, _ text: String, folder: String) -> Bool {
        let id = selectedChat ?? -(localSessions.count + 1)
        let thread = local ?? LocalSession(TaskItem(id: id, title: String(text.prefix(90)), status: "working", project: selectedProject, need: "", updated: 0, mode: "direct"), folder: folder, provider: provider)
        guard thread.process == nil else { flash("Wait for the current turn to finish."); return false }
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
            if local === thread { refreshWorkspace() }
        }
        return true
    }

    private func localExecutable(_ provider: String) -> String? {
        let name = provider == "antigravity" ? "agy" : provider
        return ["codex", "claude", "agy"].contains(name) ? Self.findCli(name, pathEnv: loginPath) : nil
    }
    private var sendQueue: Task<Void, Never>?

    func send(_ draft: String, files: [URL]) async -> Bool {
        let tid = selectedChat, proj = selectedProject, cwd = activeCwd, folder = chatFolder, m = mode, eff = effort, prov = provider, mod = model, fresh = selectedChat == nil && (direct || !folder.isEmpty)
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var previewParts = trimmed.isEmpty ? [] : [trimmed]
        for url in files { previewParts.append("Attachment: \(url.path)") }
        let previewText = previewParts.joined(separator: "\n\n")
        guard !previewText.isEmpty else { return false }
        if !folder.isEmpty && FileManager.default.fileExists(atPath: folder),
           let exe = localExecutable(local?.provider ?? prov) {
            return runLocal(exe, previewText, folder: folder)
        }
        if local != nil { flash("Local CLI or folder unavailable."); return false }
        let pid = nextPendingId; nextPendingId -= 1
        pendingMessages.append(PendingMessage(id: pid, target: tid, folder: folder, text: previewText))
        if selectedChat == tid && chatFolder == folder {
            ownerSendRevision &+= 1
            applyLog(target: tid, folder: folder)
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
                    flash("Couldn't attach \(url.lastPathComponent). Files must be readable and 25 MB or smaller."); return false
                }
                parts.append("Attachment: \(path)")
            }
            let text = parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
            guard !text.isEmpty else {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                return false
            }
            let bodyText = m == "plan" ? "[PLAN MODE: outline a plan and wait before editing]\n\(text)" : text
            statusNote = ""
            let ok = if let tid { await api("POST", "/api/tasks/\(tid)/message", body: ["text": bodyText], timeout: 30) }
                     else if fresh { await api("POST", "/api/sessions", body: ["prompt": bodyText, "folder": folder, "project": folder.isEmpty ? "" : proj, "provider": prov, "model": mod, "effort": eff], timeout: 30) }
                     else { await api("POST", "/api/requests", body: ["text": bodyText, "node": "mac", "context": ["project": proj, "folder": cwd, "mode": m, "effort": eff, "provider": prov, "model": mod]], timeout: 30) }
            if ok == nil {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                if statusNote.isEmpty { flash("Can’t reach Hive; your draft is saved") }
            } else if fresh {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == nil, chatFolder == folder, let id = (ok as? [String: Any])?["id"] as? Int { open(task: id) }
            } else if let idx = pendingMessages.firstIndex(where: { $0.id == pid }) {
                pendingMessages[idx].sent = true
            }
            refreshState(); refreshChat(); return ok != nil
        }
        sendQueue = Task { _ = await task.value }
        return await task.value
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
            if effort != "default" { a += ["--effort", effort] }
            if let s = sid { a += ["--resume", s] }
            return a
        default:
            var a = ["--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default" { a += ["--effort", effort] }
            if let s = sid { a += ["--conversation", s] }
            return a + ["--print", text]
        }
    }

    func addRule(scope: String = "") {
        let t = ruleInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; ruleInput = ""
        let check = ruleCheck.trimmingCharacters(in: .whitespacesAndNewlines); ruleCheck = ""
        Task { _ = await api("POST", "/api/rules", body: ["text": t, "quote": t, "scope": scope, "check_cmd": check]); refreshState() }
    }
    func deleteRule(_ id: Int) { Task { _ = await api("DELETE", "/api/rules/\(id)"); refreshState() } }
    func settleTask(_ id: Int) {
        Task {
            _ = await api("POST", "/api/tasks/\(id)/end", body: ["done": true, "outcome": "Closed from Board"])
            refreshState()
        }
    }
    func dropSelectedTask() {
        if let local {
            local.task.status = "dropped"
            if let p = local.process, p.isRunning { p.terminate() }
            openHive(); return
        }
        guard let tid = selectedChat, tid > 0 else { return }
        Task { _ = await api("POST", "/api/tasks/\(tid)/drop"); refreshState() }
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
    func reinstallServer() {
        guard !reinstalling else { return }
        reinstalling = true; reinstallResult = ""; reinstallFailed = false; statusNote = "Updating Hive Server…"
        Task {
            defer { reinstalling = false }
            if let r = await api("POST", "/api/reinstall", body: ["pull": true], timeout: 600) as? [String: Any] {
                let msg = (r["message"] as? String) ?? (r["text"] as? String) ?? ""
                let from = r["previous"] as? String ?? "", to = r["commit"] as? String ?? ""
                // One line for the card: the commit now running, and whether main moved (or why the server didn't pull).
                let kept = msg.range(of: #"\(kept local branch [^)]*\)"#, options: .regularExpression).map { String(msg[$0]) }
                let waits = msg.contains("restart right after")   // an Orchestrator reply is in flight; the server restarts after it
                let how = kept ?? (from.isEmpty || to.isEmpty ? "" : from == to ? "(already on latest main)" : "(updated from \(from.prefix(7)))")
                reinstallResult = [(waits ? "Updated server" : "Updated & restarted server") + (to.isEmpty ? "" : " at \(to.prefix(7))"), how,
                                   waits ? "· restarts once the current reply is saved" : ""].filter { !$0.isEmpty }.joined(separator: " ")
                flash(reinstallResult)   // the change list shows under the button
                showBuild(!from.isEmpty && from != to ? "What changed · \(from) → \(to)" : "Latest in this build · \(to)", r)
            } else {
                // The server's own error; a long test or build log keeps its first line and the last few, where cargo says what broke.
                let lines = lastFailure.split(separator: "\n", omittingEmptySubsequences: true).map(String.init)
                reinstallFailed = true
                reinstallResult = lines.isEmpty ? "Server update failed or server unreachable."
                    : lines.count == 1 ? "Server update failed: \(lines[0])"
                    : (lines.count > 6 ? [lines[0], "…"] + lines.suffix(4) : lines).joined(separator: "\n")
                if statusNote == "Updating Hive Server…" { flash("Server update failed or server unreachable.") }
            }
        }
    }
    func loadChangelog() { Task { if let r = await api("GET", "/api/changelog") as? [String: Any] { showBuild("What’s in this build", r) } } }
    private func showBuild(_ note: String, _ r: [String: Any]) { buildNote = note; buildChanges = r["changes"] as? [String] ?? [] }

    func openApp(_ slug: String) { if let n = node, let url = URL(string: "\(n.base)/app/\(slug)?key=\(n.token)") { NSWorkspace.shared.open(url) } }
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
    private var marketQuery = ""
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
        if type == "openNative", let target = body["target"] as? String {
            if let url = URL(string: target), ["http", "https"].contains(url.scheme ?? "") { NSWorkspace.shared.open(url); return }
            let path = (target as NSString).expandingTildeInPath
            if FileManager.default.fileExists(atPath: path) { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]); return }
        }
        Task { _ = await api("POST", "/api/tasks/\(task)/\(type == "state" ? "state" : "action")", body: body) }
    }
    func deleteApp(_ slug: String) { apps.removeAll { $0.slug == slug }; Task { _ = await api("DELETE", "/api/apps/\(slug)"); refreshState() } }
    func deleteObject(_ id: Int) { objects.removeAll { $0.id == id }; notes.removeAll { $0.id == id }; Task { _ = await api("DELETE", "/api/objects/\(id)"); refreshState() } }
    func openObjectView(_ id: Int) { if let url = URL(string: "http://127.0.0.1:8791/api/objects/\(id)/view") { NSWorkspace.shared.open(url) } }
    func enableSafariExtension() {
        Task {
            do { try await SFSafariApplication.showPreferencesForExtension(withIdentifier: "app.hive.mac.safari") }
            catch { flash("Open Safari → Settings → Extensions and turn on Hive.") }
        }
    }
    func getChromeExtension() { if let url = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip") { NSWorkspace.shared.open(url) } }

    // Start Hive Server on this Mac (no VM); `hive local-start` rewrites the node config the app reads on every call.
    func runLocally() {
        guard !startingLocal else { return }
        startingLocal = true; statusNote = "Starting Hive on this Mac…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["local-start"], cwd: NSHomeDirectory(), pathEnv: "")
            await MainActor.run {
                me.startingLocal = false; me.statusNote = ""
                if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110))) }
                me.refreshAll()
            }
        }
    }
    func dismissTcc() { tccDismissed = true; if appBuild != 0 { defaults.set(appBuild, forKey: "tcc.dismissed") } }
    func openPrivacySettings() { if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") { NSWorkspace.shared.open(url) } }

    func decide(_ a: ApprovalItem, action: String, comment: String) async -> Bool {
        let body: [String: Any] = ["action": action, "approved": action == "approve", "comment": comment]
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

// MARK: - Look

// Hive's look, shared with the dashboard: warm ink, cream text, honey for the one main action, Inter throughout. Dark only.
extension Color { init(hex: UInt32) { self.init(.sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255) } }
enum Ink {
    static let bg = Color(hex: 0x14110F), side = Color(hex: 0x181512), card = Color(hex: 0x1C1916), hover = Color(hex: 0x25211D), on = Color(hex: 0x2F2A25)
    static let text = Color(hex: 0xF6F1E6), muted = Color(hex: 0xB5ADA2), faint = Color(hex: 0x8A8277), line = Color(hex: 0x2D2924), strong = Color(hex: 0x48413A)
    static let honey = Color(hex: 0xF0B43A), onHoney = Color(hex: 0x1D1404), honeyBg = Color(hex: 0x2B2212), link = Color(hex: 0xE8C58C)
    static let alert = Color(hex: 0xF08A6C), alertBg = Color(hex: 0x2A1814), alertLine = Color(hex: 0x553026), good = Color(hex: 0x8FC79A), goodBg = Color(hex: 0x17251B)
}
func inter(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font { .custom("Inter", fixedSize: size).weight(weight) }
func mono(_ size: CGFloat = 12) -> Font { .system(size: size, design: .monospaced) }

struct Logo: View {
    let size: CGFloat
    var body: some View { Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)) }
}
struct Hair: View { var body: some View { Rectangle().fill(Ink.line).frame(height: 1) } }

struct Spinner: View {
    var body: some View { NativeSpinner().frame(width: 11, height: 11) }
}

private struct NativeSpinner: NSViewRepresentable {
    func makeNSView(context: Context) -> NSProgressIndicator {
        let view = NSProgressIndicator()
        view.style = .spinning; view.controlSize = .small; view.isIndeterminate = true
        view.startAnimation(nil)
        return view
    }
    func updateNSView(_ view: NSProgressIndicator, context: Context) {}
}

struct Tag: View {
    let text: String
    var color = Ink.muted, fill = Ink.hover
    var body: some View { Text(text).font(inter(11.5, .semibold)).foregroundStyle(color).lineLimit(1).padding(.horizontal, 8).padding(.vertical, 3).background(fill, in: Capsule()) }
}

// The small search box at the top of a list (rules, the Marketplace).
struct FilterField: View {
    let prompt: String
    @Binding var text: String
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").font(.system(size: 11.5)).foregroundStyle(Ink.faint)
            TextField(prompt, text: $text).textFieldStyle(.plain).font(inter(13))
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 12)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain())
            }
        }
        .padding(.horizontal, 11).frame(width: 220, height: 30)
        .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
    }
}

struct HandCursorModifier: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled
    @State private var pushed = false
    func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.pointerStyle(isEnabled ? .link : .default)
        } else {
            content.onHover { over in
                if over && isEnabled && !pushed { NSCursor.pointingHand.push(); pushed = true }
                else if (!over || !isEnabled) && pushed { NSCursor.pop(); pushed = false }
            }.onDisappear { if pushed { NSCursor.pop(); pushed = false } }
        }
    }
}
extension View { func handCursor() -> some View { modifier(HandCursorModifier()) } }

struct HandPlain: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label.handCursor() }
}

struct Pill: ButtonStyle {
    var primary = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(inter(13, .semibold)).foregroundStyle(primary ? Ink.onHoney : Ink.text).padding(.horizontal, 14).frame(height: 30)
            .background(Capsule().fill(primary ? Ink.honey : Ink.card).padding(primary ? 0 : 1)).background(Ink.strong, in: Capsule())
            .opacity(configuration.isPressed ? 0.75 : 1).contentShape(Capsule()).handCursor()
    }
}

struct IconButton: View {
    let icon, help: String
    var on = false
    let tap: () -> Void
    @State private var over = false
    var body: some View {
        Button(action: tap) {
            Image(systemName: icon).font(.system(size: 13, weight: .medium)).foregroundStyle(on ? Ink.honey : Ink.muted)
                .frame(width: 30, height: 28).background(on || over ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 8)).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).onHover { over = $0 }.help(help)
    }
}

struct Badge: View {
    let count: Int
    var body: some View { Text("\(count)").font(inter(11, .bold)).foregroundStyle(Ink.onHoney).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.honey, in: Capsule()) }
}

struct SectionLabel: View {
    let text: String
    var count = 0
    var body: some View {
        HStack(spacing: 6) {
            Text(text).font(inter(12, .semibold)).foregroundStyle(Ink.faint)
            if count > 0 { Badge(count: count) }
        }.padding(.horizontal, 10).padding(.top, 16).padding(.bottom, 5)
    }
}

// Removing takes two clicks: ✕, then a red Delete.
struct DeleteButton: View {
    let armed: Bool
    let tap: () -> Void
    var body: some View {
        Button(action: tap) {
            Text(armed ? "Delete" : "✕").font(inter(11.5, armed ? .semibold : .regular)).foregroundStyle(armed ? Ink.alert : Ink.faint)
                .padding(.horizontal, 7).padding(.vertical, 2).background(armed ? Ink.alertBg : Color.clear, in: Capsule()).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
}

func filterPill(_ title: String, count: Int = 0, active: Bool, action: @escaping () -> Void) -> some View {
    Button(action: action) {
        HStack(spacing: 6) {
            Text(title).font(inter(12.5, active ? .semibold : .medium)).lineLimit(1)
            if count > 0 {
                Text("\(count)").font(inter(11)).foregroundStyle(active ? Ink.onHoney : Ink.faint)
                    .padding(.horizontal, 6).padding(.vertical, 1).background(active ? Ink.honey : Ink.hover, in: Capsule())
            }
        }
        .foregroundStyle(active ? Ink.text : Ink.muted)
        .padding(.horizontal, 11).frame(height: 28)
        .background(active ? Ink.on : Ink.card, in: Capsule())
        .overlay(Capsule().strokeBorder(active ? Ink.strong : Ink.line))
        .contentShape(Capsule())
    }.buttonStyle(HandPlain())
}

// A top-bar tab; `count` is one quiet grey number (never an alert color) for what is waiting on you.
func tabButton(_ title: String, on: Bool, count: Int = 0, tap: @escaping () -> Void) -> some View {
    Button(action: tap) {
        HStack(spacing: 5) {
            Text(title).font(inter(13, on ? .semibold : .regular)).foregroundStyle(on ? Ink.text : Ink.muted)
            if count > 0 { Text("\(count)").font(inter(11, .semibold)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.hover, in: Capsule()) }
        }.padding(.horizontal, 11).frame(height: 28).background(on ? Ink.on : Color.clear, in: Capsule()).contentShape(Capsule())
    }.buttonStyle(HandPlain())
}

struct Card<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: .infinity, alignment: .leading)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.line))
    }
}

struct Field: View {
    let prompt: String
    @Binding var text: String
    var submit: () -> Void = {}
    @FocusState private var focus: Bool
    var body: some View {
        TextField(prompt, text: $text).textFieldStyle(.plain).font(inter(14)).focused($focus).onSubmit(submit).padding(.horizontal, 13).frame(height: 38)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(focus ? Ink.honey : Ink.strong))
    }
}

struct BoardSession: Identifiable {
    let tasks: [TaskItem]
    let focus: TaskItem
    var id: String { focus.groupKey }
    init(_ group: [TaskItem]) {
        tasks = group
        focus = group.first { $0.status == "needs" } ?? group.first { $0.status == "working" }
            ?? group.first { IdeStore.pending.contains($0.status) } ?? group[0]
    }
    static func grouped(_ tasks: [TaskItem]) -> [BoardSession] {
        let newest = tasks.filter { $0.status != "dropped" }.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        return Dictionary(grouping: newest, by: \.groupKey).values.map(BoardSession.init).sorted {
            ($0.tasks[0].updated, $0.tasks[0].id) > ($1.tasks[0].updated, $1.tasks[0].id)
        }
    }
}

extension IdeStore {
    var allTasks: [TaskItem] { tasks + localSessions.values.map(\.task) }
    var sessions: [BoardSession] { BoardSession.grouped(allTasks) }
    var task: TaskItem? { selectedChat.flatMap { id in localSessions[id]?.task ?? tasks.first { $0.id == id } } }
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
    // A rule's exact scope: Global, a folder's full path, or the scope as stored (project:…, site:…, app:…).
    static func scopeName(_ scope: String) -> String {
        scope.isEmpty ? "Global" : scope.hasPrefix("folder:") ? String(scope.dropFirst(7)) : scope
    }
}

// Idea Space: saving a note only writes it into Hive's objects (kind "note"); an agent steps in only when a note is handed over.
extension IdeStore {
    var onHome: Bool { page == .chat && dashboard && selectedChat == nil && !inFolder }
    func saveNote(_ draft: String) async -> Bool {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return true }
        let title = String(text.prefix { $0 != "\n" }.prefix(240))
        let saved = await api("POST", "/api/objects", body: ["kind": "note", "scope": selectedProject.isEmpty ? "" : "project:\(selectedProject)", "status": "open", "title": title, "data": ["text": text]]) != nil
        refreshState(); return saved
    }
    func setNote(_ n: ObjectItem, status: String? = nil, data: [String: Any]? = nil) async {
        var body: [String: Any] = [:]; body["status"] = status; body["data"] = data
        _ = await api("PATCH", "/api/objects/\(n.id)", body: body); refreshState()
    }
    func handNote(_ n: ObjectItem) {
        Task {
            let project = n.scope.hasPrefix("project:") ? String(n.scope.dropFirst(8)) : ""
            guard let r = await api("POST", "/api/requests", body: ["text": n.text, "node": "mac", "context": ["project": project]]) as? [String: Any] else { return }
            await setNote(n, status: "handed", data: ["text": n.text, "request_id": r["id"] ?? 0])
        }
    }
    // A handed note opens its agent; until Hive has made the task, the Orchestrator's Activity shows it being picked up.
    func openNote(_ n: ObjectItem) {
        Task {
            var tid = n.taskId
            if tid == 0, n.requestId > 0, let r = await api("GET", "/api/requests/\(n.requestId)") as? [String: Any],
               let id = ((r["tasks"] as? [[String: Any]])?.first?["id"] as? NSNumber)?.intValue {
                tid = id
                await setNote(n, data: ["text": n.text, "request_id": n.requestId, "task_id": id])
            }
            if tid > 0 { open(task: tid) } else { newAgent() }
        }
    }
    func organizeNotes() {
        let open = notes.filter { $0.status == "open" }
        let list = open.map { "- #\($0.id) \($0.text)" }.joined(separator: "\n")
        Task {
            _ = await api("POST", "/api/requests", body: ["text": "Organize my Idea Space: cluster these \(open.count) open notes (Hive objects of kind \"note\"), surface connections between them, and save the result as clean structured objects. Keep my original notes.\n\n\(list)", "node": "mac"])
            refreshState()
        }
    }
    // + New Agent: the Orchestrator's own conversation, the one place on Home where you write to an agent.
    func newAgent() { openHive(); dashboard = false }
}

// MARK: - Window

struct ContentView: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        VStack(spacing: 0) {
            TopBar(s: s)
            Hair()
            if !s.serverOnline || s.tccNotice { ConnectionBanner(s: s) }
            switch s.page {
            case .chat:
                HStack(spacing: 0) {
                    Workspace(s: s)
                    if s.inFolder && s.showRight { Rectangle().fill(Ink.line).frame(width: 1); FolderPane(s: s).frame(width: 370) }
                }
            case .agents: AgentsPage(s: s)
            case .rules: RulesPage(s: s).id(s.searchResult)
            case .knowledge: KnowledgePage(s: s).id(s.searchResult)
            case .apps: AppsPage(s: s)
            case .devices: DevicesPage(s: s)
            case .accounts: AccountsPage(s: s)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
        .disabled(s.searching)
        .overlay {
            if s.searching {
                Color.black.opacity(0.45).onTapGesture { s.searching = false }
                WorkspaceSearch(s: s)
            }
        }
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark).ignoresSafeArea()
        .sheet(isPresented: $s.showBranchSheet) { BranchSheet(s: s) }
    }
}

struct WorkspaceSearch: View {
    @ObservedObject var s: IdeStore
    @State private var query = ""
    @FocusState private var focused: Bool
    private func matches(_ text: String) -> Bool { query.isEmpty || text.localizedCaseInsensitiveContains(query) }
    private func hit(_ label: String, _ text: String, action: @escaping () -> Void) -> some View {
        Button { s.searching = false; action() } label: {
            HStack { Tag(text: label); Text(text).lineLimit(2).multilineTextAlignment(.leading); Spacer() }
                .padding(8).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
    var body: some View {
        let sessions = s.sessions
        VStack(spacing: 8) {
            HStack {
                Image(systemName: "magnifyingglass")
                TextField("Search sessions, tasks, rules and data", text: $query).textFieldStyle(.plain).focused($focused)
                IconButton(icon: "xmark", help: "Close") { s.searching = false }
            }.padding(.horizontal, 8)
            Hair()
            ScrollView {
                LazyVStack(alignment: .leading) {
                    ForEach(sessions.filter { matches("\($0.focus.title) \($0.focus.agentName) \($0.focus.project) \($0.focus.sourceLabel)") }) { g in
                        hit("Session", g.focus.title) { s.open(task: g.focus.id) }
                    }
                    if !query.isEmpty {
                        ForEach(s.allTasks.filter { matches("#\($0.id) \($0.title) \($0.quote) \($0.outcome)") }) { t in
                            hit("#\(t.id)", t.title) { s.open(task: t.id) }
                        }
                        ForEach(s.rules.filter { matches("R\($0.id) \($0.text) \($0.scope)") }) { r in
                            hit("R\(r.id)", r.text) { s.show(.rules, result: "r\(r.id)") }
                        }
                        ForEach(s.facts.filter { matches("\($0.key) \($0.value)") }) { f in
                            hit(f.section, "\(f.key) · \(f.value)") { s.show(.knowledge, result: f.section) }
                        }
                        ForEach(s.objects.filter { matches("\($0.kind) \($0.title) \($0.summary)") }) { o in
                            hit(o.kind, "\(o.title) · \(o.summary)") { s.show(.knowledge, result: "obj:\(o.kind)") }
                        }
                    }
                }
            }
        }.padding(14).frame(width: 590, height: 420).background(Ink.card, in: RoundedRectangle(cornerRadius: 20))
        .overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(Ink.strong)).shadow(radius: 30)
        .onAppear { focused = true; s.refreshState() }.onExitCommand { s.searching = false }
    }
}

struct TaskStatus: View {
    let t: TaskItem
    var body: some View {
        Tag(text: t.status == "needs" ? "Needs you" : t.status.capitalized,
            color: t.status == "working" ? Ink.honey : t.status == "needs" ? Ink.alert : Ink.muted).fixedSize()
    }
}

struct TopBar: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        let chat = s.page == .chat, t = chat ? s.task : nil
        HStack(spacing: 6) {
            Logo(size: 20).padding(.trailing, 4)
            if chat && (s.selectedChat != nil || s.inFolder) {
                Button("← Agents") { s.show(.agents) }.buttonStyle(HandPlain()).foregroundStyle(Ink.muted)
                Text(t?.title ?? (s.inFolder ? s.folderTitle : "Objective #\(s.selectedChat ?? 0)")).font(inter(14, .semibold)).lineLimit(1)
                if let t { TaskStatus(t: t); Tag(text: t.harness).fixedSize() }
            } else {
                tabButton("Ideas", on: s.onHome) { s.openHive() }
                tabButton("Agents", on: s.page == .agents, count: s.approvals.count + s.sessions.filter { $0.focus.status == "needs" }.count) { s.show(.agents) }
                tabButton("Rules", on: s.page == .rules) { s.show(.rules) }
                tabButton("Data", on: s.page == .knowledge) { s.show(.knowledge) }
                tabButton("Devices", on: s.page == .devices) { s.show(.devices) }
            }
            Spacer(minLength: 8)
            if !s.statusNote.isEmpty { Text(s.statusNote).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
            if t != nil && !s.inFolder {
                HStack(spacing: 2) {
                    tabButton("Workspace", on: s.dashboard) { s.dashboard = true }
                    tabButton("Activity", on: !s.dashboard) { s.dashboard = false }
                }.padding(3).background(Ink.card, in: Capsule()).fixedSize()
            }
            Menu {
                if let t, t.status == "needs" || IdeStore.active.contains(t.status) {
                    Button("Drop") { s.dropSelectedTask() }
                }
                if t == nil && !s.inFolder { Button("Activity") { s.openHive(); s.dashboard = false } }
                if s.inFolder {
                    Button("Changes (\(s.gitChanges.count))") { s.toggleChanges() }
                    Button("Terminal") { s.showTerm.toggle() }
                }
                if let path = s.projects.first(where: { $0.slug == t?.project && !$0.path.isEmpty })?.path {
                    Button("Open Folder") { NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
                } else {
                    Button("Open Folder…") { s.addProjectFolder() }
                }
                Divider()
                Button("Apps") { s.show(.apps) }
                Button("Accounts") { s.show(.accounts) }
            } label: { Image(systemName: "ellipsis").frame(width: 24, height: 28) }
            .menuIndicator(.hidden).menuStyle(.borderlessButton).fixedSize().handCursor().help("More")
            Button { s.searching = true } label: { Label("⌘K", systemImage: "magnifyingglass") }
                .buttonStyle(Pill()).keyboardShortcut("k").help("Search")
        }.padding(.leading, 76).padding(.trailing, 16).frame(height: 54).lineLimit(1)
    }
}

// What stands between you and Hive: the server can't be reached (retry, or run it right here), or macOS reset Hive's permissions.
struct ConnectionBanner: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        VStack(spacing: 8) {
            if !s.serverOnline {
                let detail = [s.serverAddress, s.connectionError].filter { !$0.isEmpty }.joined(separator: " · ")
                HStack(spacing: 12) {
                    Image(systemName: "bolt.horizontal.circle").font(.system(size: 18, weight: .medium)).foregroundStyle(Ink.alert)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Can’t reach Hive Server").font(inter(13.5, .semibold))
                        if !detail.isEmpty { Text(detail).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                    }
                    Spacer(minLength: 8)
                    Button("Retry") { s.refreshAll() }.buttonStyle(Pill())
                    Button { s.runLocally() } label: { HStack(spacing: 6) { if s.startingLocal { Spinner() }; Text("Run Locally (Zero VM)") } }
                        .buttonStyle(Pill(primary: true)).disabled(s.startingLocal)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.alertLine))
            }
            if s.tccNotice {
                HStack(spacing: 10) {
                    Image(systemName: "lock.shield").font(.system(size: 12.5, weight: .medium)).foregroundStyle(Ink.honey)
                    Text("macOS reset Hive’s Accessibility or Screen Recording access. Remove Hive with “–”, then add it back.").font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(1)
                        .help("This often follows a macOS or Hive update. In Privacy & Security → Accessibility and Screen Recording, select Hive, click “–”, then “+” to add it again.")
                    Spacer(minLength: 8)
                    Button { s.openPrivacySettings() } label: { Text("Open Privacy Settings").font(inter(12.5, .semibold)).foregroundStyle(Ink.link).underline(true, color: Ink.link.opacity(0.45)) }.buttonStyle(HandPlain())
                    Button { s.dismissTcc() } label: { Image(systemName: "xmark").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Dismiss")
                }
                .padding(.horizontal, 12).frame(height: 34)
                .background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
        }.padding(.horizontal, 22).padding(.bottom, 8)
    }
}

// MARK: - Chat

enum ChatAttachments {
    static func directory() throws -> URL {
        let url = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hive/Attachments", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    static func copy(_ source: URL) throws -> URL {
        let scoped = source.startAccessingSecurityScopedResource()
        defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appendingPathComponent(source.lastPathComponent)
        try FileManager.default.copyItem(at: source, to: target)
        return target
    }

    static func save(_ data: Data, extension ext: String) throws -> URL {
        let url = try directory().appendingPathComponent("Screenshot-\(UUID().uuidString).\(ext)")
        try data.write(to: url, options: .atomic)
        return url
    }

    static func receivePromises(_ board: NSPasteboard, attach: @escaping (URL) -> Void, failed: @escaping () -> Void) -> Bool {
        guard let promises = board.readObjects(forClasses: [NSFilePromiseReceiver.self], options: nil) as? [NSFilePromiseReceiver], !promises.isEmpty else { return false }
        do {
            let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for promise in promises {
                promise.receivePromisedFiles(atDestination: folder, options: [:], operationQueue: .main) { url, error in
                    if error == nil { attach(url) } else { failed() }
                }
            }
            return true
        } catch { failed(); return false }
    }
}

struct AttachmentPreview: View {
    let path: String
    var compact = false
    @State private var picture: NSImage?

    var body: some View {
        Group {
            if let picture {
                Image(nsImage: picture).resizable().scaledToFit()
                    .frame(maxWidth: compact ? 140 : 480, maxHeight: compact ? 96 : 320)
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .accessibilityLabel("Screenshot: \((path as NSString).lastPathComponent)")
            } else {
                Label((path as NSString).lastPathComponent, systemImage: "paperclip").font(inter(12)).lineLimit(1)
            }
        }
        .task(id: path) {
            picture = nil
            let url = URL(fileURLWithPath: path)
            let type = UTType(filenameExtension: url.pathExtension)
            guard type?.conforms(to: .image) == true else { return }
            if let image = NSImage(contentsOf: url) { picture = image; return }
            // Uploaded paths carry the file ID; fetch through the authenticated node bridge.
            let id = url.lastPathComponent.split(separator: "-", maxSplits: 1).first.flatMap { Int($0) }
            if url.deletingLastPathComponent().lastPathComponent == "files", let id,
               let data = await IdeStore.shared.apiData("GET", "/api/files/\(id)"), !Task.isCancelled {
                picture = NSImage(data: data)
            }
        }
    }
}

struct Workspace: View {
    @ObservedObject var s: IdeStore
    @State private var files: [URL] = []
    @State private var quotes: [String] = []
    @State private var focusComposerToken = 0
    private func addQuote(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if !quotes.contains(trimmed) { quotes.append(trimmed) }
        focusComposerToken += 1
    }
    private func acceptDrop(_ providers: [NSItemProvider]) -> Bool {
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                _ = provider.loadObject(ofClass: URL.self) { url, _ in
                    do {
                        guard let url else { throw CocoaError(.fileReadUnknown) }
                        let saved = try ChatAttachments.copy(url)
                        DispatchQueue.main.async { files.append(saved) }
                    } catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped file" } }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    do {
                        guard let data else { throw CocoaError(.fileReadUnknown) }
                        let url = try ChatAttachments.save(data, extension: type.preferredFilenameExtension ?? "png")
                        DispatchQueue.main.async { files.append(url) }
                    } catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped picture" } }
                }
            }
        }; return true
    }

    var body: some View {
        VStack(spacing: 0) {
            if s.dashboard && !s.inFolder {
                if let t = s.task {
                    ObjectiveDashboardView(t: t, s: s).id(t.id)
                } else {
                    HomeView(s: s)
                }
            } else {
                ChatHistoryDropHost(s: s, onQuote: addQuote, attach: { files.append($0) }, failed: { s.statusNote = "Couldn't read dropped picture" })
            }
            if !s.onHome { Composer(s: s, files: $files, quotes: $quotes, focusToken: focusComposerToken) }
            if s.inFolder && s.showTerm { TerminalPane(s: s) }
        }.onDrop(of: [UTType.fileURL, .image], isTargeted: nil, perform: acceptDrop)
        .task(id: s.direct) { if s.direct { focusComposerToken += 1 } }
    }
}

// A task's live view: the agent's own HTML (Hive's Design Kit and SDK already lead it), shown locked down. Hive's token
// never enters the page: stored media and Hive's font load through `hive-view:`, which this app answers itself, and the
// page's controls talk back through the "hive" message handler. No other network, no navigation, nothing stored.
struct TaskDashboard: NSViewRepresentable {
    let id: Int
    let version: Int64
    @Binding var loading: Bool
    static let base = URL(string: "hive-view://task/")!
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: hive-view:; media-src blob: hive-view:; font-src data: hive-view:; form-action 'none'\">"
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading) }
    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration(); config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        config.userContentController.add(context.coordinator, name: "hive")
        let view = WKWebView(frame: .zero, configuration: config); view.navigationDelegate = context.coordinator
        view.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { view.underPageBackgroundColor = NSColor(Ink.bg) }
        view.alphaValue = 0
        view.wantsLayer = true; view.layer?.cornerRadius = 16; view.layer?.masksToBounds = true
        return view
    }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.show(id, version, in: view) }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", html = Data(), task = 0
        private var navigation: WKNavigation?
        private var fetching = Set<ObjectIdentifier>()
        private let loading: Binding<Bool>
        init(loading: Binding<Bool>) { self.loading = loading }
        func show(_ id: Int, _ version: Int64, in view: WKWebView) {
            let key = "\(id).\(version)"; guard key != shown else { return }; shown = key; task = id
            Task {
                let result = await IdeStore.shared.apiData("GET", "/api/tasks/\(id)/view")
                guard key == shown else { return }
                guard let data = result else { loading.wrappedValue = false; return }
                guard data != html else { return }
                html = data; view.alphaValue = 0; loading.wrappedValue = true
                navigation = view.loadHTMLString(TaskDashboard.lock + String(decoding: data, as: UTF8.self), baseURL: TaskDashboard.base)
            }
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let m = message.body as? [String: Any], let type = m["type"] as? String else { return }
            IdeStore.shared.viewMessage(task, type, m["body"] as? [String: Any] ?? [:])
        }
        // Only Hive's stored files and font, fetched here with Hive's token; a video's range requests pass straight through.
        func webView(_ webView: WKWebView, start schemeTask: WKURLSchemeTask) {
            guard let url = schemeTask.request.url, url.path.hasPrefix("/api/files/") || url.path == "/inter.woff2", !url.path.contains(".."),
                  let node = IdeStore.shared.node, let source = URL(string: node.base + url.path) else { return schemeTask.didFailWithError(URLError(.fileDoesNotExist)) }
            var request = URLRequest(url: source); request.setValue("Bearer \(node.token)", forHTTPHeaderField: "Authorization")
            request.setValue(schemeTask.request.value(forHTTPHeaderField: "Range"), forHTTPHeaderField: "Range")
            let key = ObjectIdentifier(schemeTask); fetching.insert(key)
            Task {
                let got = try? await URLSession.shared.data(for: request)
                guard fetching.remove(key) != nil else { return }   // the page stopped waiting; answering now would throw
                guard let (data, response) = got, let http = response as? HTTPURLResponse,
                      let answer = HTTPURLResponse(url: url, statusCode: http.statusCode, httpVersion: nil, headerFields: http.allHeaderFields as? [String: String]) else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                schemeTask.didReceive(answer); schemeTask.didReceive(data); schemeTask.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop schemeTask: WKURLSchemeTask) { fetching.remove(ObjectIdentifier(schemeTask)) }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            if navigation === self.navigation { loading.wrappedValue = false }
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation else { return }
            loading.wrappedValue = false
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0.14
                webView.animator().alphaValue = 1
            }
        }
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            if action.navigationType == .linkActivated, ["http", "https"].contains(url.scheme ?? "") { NSWorkspace.shared.open(url) }
            return url.scheme == "about" || (url.scheme == TaskDashboard.base.scheme && url.path == "/") ? .allow : .cancel
        }
    }
}

// The history host receives native file promises without covering the hosted scroll view
// or intercepting mouse events used for scrolling and selecting text.
final class ChatHistoryHostingView: NSHostingView<ChatView> {
    var attach: (URL) -> Void = { _ in }
    var failed: () -> Void = {}
    private func acceptsPromise(_ board: NSPasteboard) -> Bool {
        board.canReadObject(forClasses: [NSFilePromiseReceiver.self], options: nil)
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        acceptsPromise(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        acceptsPromise(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender)
    }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        acceptsPromise(sender.draggingPasteboard) || super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        ChatAttachments.receivePromises(sender.draggingPasteboard, attach: attach, failed: failed) || super.performDragOperation(sender)
    }
}

struct ChatHistoryDropHost: NSViewRepresentable {
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void
    let attach: (URL) -> Void
    let failed: () -> Void
    func makeNSView(context: Context) -> ChatHistoryHostingView {
        let view = ChatHistoryHostingView(rootView: ChatView(s: s, onQuote: onQuote))
        view.registerForDraggedTypes(NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.attach = attach; view.failed = failed
        return view
    }
    func updateNSView(_ view: ChatHistoryHostingView, context: Context) {
        view.rootView = ChatView(s: s, onQuote: onQuote)
        view.attach = attach; view.failed = failed
    }
}

// Light Markdown: fenced code as blocks, headings and bullets tidied, the rest inline.
enum Prose {
    static func blocks(_ text: String) -> [(code: Bool, text: String)] {
        var out: [(code: Bool, text: String)] = [], cur: [String] = [], code = false
        for line in text.components(separatedBy: "\n") + ["```"] {
            guard line.trimmingCharacters(in: .whitespaces).hasPrefix("```") else { cur.append(line); continue }
            let t = cur.joined(separator: "\n").trimmingCharacters(in: .newlines)
            if !t.isEmpty { out.append((code, t)) }
            cur = []; code.toggle()
        }
        return out
    }
    static func inline(_ text: String) -> AttributedString {
        let lines = text.components(separatedBy: "\n").map { line -> String in
            let t = line.drop(while: { $0 == " " })
            if t.hasPrefix("#") { let h = t.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces); return h.isEmpty ? line : "**\(h)**" }
            if t.hasPrefix("- ") || t.hasPrefix("* ") { return String(line.prefix(line.count - t.count)) + "• " + t.dropFirst(2) }
            return line
        }
        return (try? AttributedString(markdown: lines.joined(separator: "\n"), options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
    }
    static func attributed(_ text: String, code: Bool) -> NSAttributedString {
        if code {
            return NSAttributedString(string: text, attributes: [
                .font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular),
                .foregroundColor: NSColor(Ink.muted),
            ])
        }
        let base = NSFont(name: "Inter", size: 14.5) ?? NSFont.systemFont(ofSize: 14.5)
        let bold = NSFont(name: "Inter-SemiBold", size: 14.5) ?? NSFont.systemFont(ofSize: 14.5, weight: .semibold)
        let italic = NSFontManager.shared.convert(base, toHaveTrait: .italicFontMask)
        let boldItalic = NSFontManager.shared.convert(bold, toHaveTrait: .italicFontMask)
        let monoFont = NSFont.monospacedSystemFont(ofSize: 13.5, weight: .regular)
        let para = NSMutableParagraphStyle()
        para.lineSpacing = 4
        let parsed = inline(text)
        let out = NSMutableAttributedString()
        for run in parsed.runs {
            let s = String(parsed[run.range].characters)
            let intent = run.inlinePresentationIntent ?? []
            let font: NSFont
            if intent.contains(.code) { font = monoFont }
            else if intent.contains(.stronglyEmphasized) && intent.contains(.emphasized) { font = boldItalic }
            else if intent.contains(.stronglyEmphasized) { font = bold }
            else if intent.contains(.emphasized) { font = italic }
            else { font = base }
            var attrs: [NSAttributedString.Key: Any] = [
                .font: font,
                .foregroundColor: run.link != nil ? NSColor(Ink.link) : NSColor(Ink.text),
                .paragraphStyle: para,
            ]
            if intent.contains(.code) { attrs[.backgroundColor] = NSColor(Ink.card) }
            if let link = run.link { attrs[.link] = link }
            out.append(NSAttributedString(string: s, attributes: attrs))
        }
        return out
    }
}

final class ReplyTextView: NSTextView {
    @MainActor static weak var active: ReplyTextView?
    var sourceText = ""
    var isCode = false
    var wraps = true
    var onQuote: (String) -> Void = { _ in }
    var onSelectionChange: ((String, CGRect)?) -> Void = { _ in }

    var selectedSnippet: String {
        let r = selectedRange()
        guard r.length > 0 else { return "" }
        let ns = string as NSString
        guard r.location >= 0, r.location + r.length <= ns.length else { return "" }
        return ns.substring(with: r).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func selectionRect() -> CGRect {
        let r = selectedRange()
        guard r.length > 0, let lm = layoutManager, let tc = textContainer else { return .zero }
        let gr = lm.glyphRange(forCharacterRange: r, actualCharacterRange: nil)
        var rect = lm.boundingRect(forGlyphRange: gr, in: tc)
        rect.origin.x += textContainerOrigin.x
        rect.origin.y += textContainerOrigin.y
        return rect
    }

    func clearSelection() {
        if selectedRange().length > 0 { setSelectedRange(NSRange(location: 0, length: 0)) }
        onSelectionChange(nil)
        if Self.active === self { Self.active = nil }
    }

    @objc func replyToSelection() {
        let snippet = selectedSnippet
        guard !snippet.isEmpty else { return }
        onQuote(snippet)
        clearSelection()
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = super.menu(for: event) ?? NSMenu()
        if !selectedSnippet.isEmpty {
            let item = NSMenuItem(title: "Reply to selection", action: #selector(replyToSelection), keyEquivalent: "")
            item.target = self
            menu.insertItem(.separator(), at: 0)
            menu.insertItem(item, at: 0)
        }
        return menu
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if window?.firstResponder === self,
           event.modifierFlags.intersection(.deviceIndependentFlagsMask) == [.command, .shift],
           event.charactersIgnoringModifiers?.lowercased() == "r",
           !selectedSnippet.isEmpty {
            replyToSelection()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func layout() {
        super.layout()
        if wraps, let tc = textContainer, bounds.width > 0, tc.containerSize.width != bounds.width {
            tc.containerSize = NSSize(width: bounds.width, height: .greatestFiniteMagnitude)
        }
    }
}

private struct SelectableTextRepresentable: NSViewRepresentable {
    let text: String
    let code: Bool
    let wraps: Bool
    let onQuote: (String) -> Void
    let onSelectionChange: ((String, CGRect)?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> ReplyTextView {
        let view = ReplyTextView(frame: .zero)
        view.isEditable = false
        view.isSelectable = true
        view.drawsBackground = false
        view.textContainerInset = .zero
        view.textContainer?.lineFragmentPadding = 0
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        view.linkTextAttributes = [
            .foregroundColor: NSColor(Ink.link),
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .cursor: NSCursor.pointingHand,
        ]
        view.delegate = context.coordinator
        apply(view)
        return view
    }

    func updateNSView(_ view: ReplyTextView, context: Context) {
        view.onQuote = onQuote
        view.onSelectionChange = onSelectionChange
        view.wraps = wraps
        if view.sourceText != text || view.isCode != code {
            apply(view)
        }
    }

    private func apply(_ view: ReplyTextView) {
        view.sourceText = text
        view.isCode = code
        view.wraps = wraps
        view.textStorage?.setAttributedString(Prose.attributed(text, code: code))
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ReplyTextView, context: Context) -> CGSize? {
        guard let lm = nsView.layoutManager, let tc = nsView.textContainer else { return nil }
        let targetWidth = wraps ? max(1, proposal.width ?? 680) : CGFloat.greatestFiniteMagnitude
        tc.containerSize = NSSize(width: targetWidth, height: .greatestFiniteMagnitude)
        lm.ensureLayout(for: tc)
        let used = lm.usedRect(for: tc)
        return CGSize(width: wraps ? targetWidth : max(1, ceil(used.width)), height: max(18, ceil(used.height)))
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? ReplyTextView else { return }
            let snippet = view.selectedSnippet
            if snippet.isEmpty {
                view.onSelectionChange(nil)
                if ReplyTextView.active === view { ReplyTextView.active = nil }
            } else {
                if ReplyTextView.active !== view { ReplyTextView.active?.clearSelection() }
                ReplyTextView.active = view
                view.onSelectionChange((snippet, view.selectionRect()))
            }
        }
    }
}

struct SelectableText: View {
    let text: String
    var code = false
    var wraps = true
    let onQuote: (String) -> Void
    @State private var selection: (text: String, rect: CGRect)? = nil
    @State private var width: CGFloat = 0

    var body: some View {
        SelectableTextRepresentable(text: text, code: code, wraps: wraps, onQuote: {
            selection = nil
            onQuote($0)
        }, onSelectionChange: { selection = $0 })
        .background(GeometryReader { g in
            Color.clear.onAppear { width = g.size.width }.onChange(of: g.size.width) { _, w in width = w }
        })
        .overlay(alignment: .topLeading) {
            if let sel = selection {
                let x = max(0, min(sel.rect.midX - 38, max(0, width - 78)))
                let y = sel.rect.minY >= 34 ? sel.rect.minY - 32 : sel.rect.maxY + 6
                Button {
                    let snippet = sel.text
                    selection = nil
                    ReplyTextView.active?.clearSelection()
                    onQuote(snippet)
                } label: {
                    Label("Reply", systemImage: "arrowshape.turn.up.left.fill")
                        .font(inter(12, .semibold))
                        .foregroundStyle(Ink.onHoney)
                        .padding(.horizontal, 10).padding(.vertical, 5)
                        .background(Ink.honey, in: Capsule())
                        .shadow(color: .black.opacity(0.35), radius: 6, y: 2)
                }
                .buttonStyle(HandPlain())
                .help("Reply to selected text (⌘⇧R)")
                .offset(x: x, y: y)
                .zIndex(10)
            }
        }
    }
}

struct MessageView: View, Equatable {
    let e: ChatEntry
    var source = "Orchestrator"   // the task's real source, so an outside harness's lines are never labelled Orchestrator
    let openTask: (Int) -> Void
    let quoteText: (String) -> Void
    static func == (a: MessageView, b: MessageView) -> Bool { a.e == b.e && a.source == b.source }
    var body: some View {
        if ["session input", "model input"].contains(e.who) {
            DisclosureGroup(e.who == "session input" ? "Worker instructions · Orchestrator" : "Worker turn input") {
                Text(e.text).font(mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.font(inter(13)).foregroundStyle(Ink.muted)
        } else if e.who == "thinking" {
            VStack(alignment: .leading, spacing: 4) {
                Text("Thinking").font(inter(11.5, .semibold)).foregroundStyle(Ink.faint)
                Text(e.text).font(inter(13).italic()).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
            }.padding(.leading, 10).overlay(alignment: .leading) {
                RoundedRectangle(cornerRadius: 1).fill(Ink.line).frame(width: 2)
            }.frame(maxWidth: .infinity, alignment: .leading)
        } else if e.who.hasPrefix("owner") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(e.text.components(separatedBy: "\n\n").enumerated()), id: \.offset) { _, part in
                    if part.hasPrefix("Attachment: ") {
                        AttachmentPreview(path: String(part.dropFirst("Attachment: ".count)))
                    } else if let quoted = Composer.extractQuote(part) {
                        HStack(alignment: .top, spacing: 8) {
                            RoundedRectangle(cornerRadius: 1.5).fill(Ink.honey).frame(width: 2.5)
                            Text(quoted).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                        }.padding(.vertical, 2)
                    } else {
                        Text(part).font(inter(14.5)).lineSpacing(3).textSelection(.enabled)
                    }
                }
            }.padding(.horizontal, 14).padding(.vertical, 9)
                .background(Ink.hover, in: RoundedRectangle(cornerRadius: 18)).frame(maxWidth: 560, alignment: .trailing).frame(maxWidth: .infinity, alignment: .trailing)
        } else {
            VStack(alignment: .leading, spacing: 7) {
                if e.task > 0 || ["done", "needs you", "hive", "orchestrator"].contains(e.who) {
                    VStack(alignment: .leading, spacing: 4) {   // sender lines sit in their own block, clear of the text below
                        if e.task > 0 {
                            Button { openTask(e.task) } label: { Text(e.text.hasPrefix("New task #") ? "Open worker #\(e.task) · \(e.tag)" : e.tag).font(inter(13, .semibold)).foregroundStyle(e.who == "done" ? Ink.good : Ink.muted).lineLimit(1).contentShape(Rectangle()) }.buttonStyle(HandPlain())
                        } else if e.who == "done" { Text("Done").font(inter(13, .semibold)).foregroundStyle(Ink.good) }
                        else if e.who == "needs you" { Text("Needs you").font(inter(13, .semibold)).foregroundStyle(Ink.alert) }
                        if ["hive", "orchestrator"].contains(e.who) { Text(source).font(inter(12, .semibold)).foregroundStyle(Ink.muted) }
                    }
                }
                ForEach(Array(Prose.blocks(e.text).enumerated()), id: \.offset) { _, b in
                    if b.code {
                        ScrollView(.horizontal, showsIndicators: false) {
                            SelectableText(text: b.text, code: true, wraps: false, onQuote: quoteText).padding(12)
                        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
                    } else {
                        SelectableText(text: b.text, onQuote: quoteText)
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

// A run of tool calls reads as one quiet line that opens on a click to reveal args & outputs.
struct StepsView: View {
    let steps: [ChatEntry]
    @Binding var open: Bool
    @State private var openSteps: Set<Int> = []
    var body: some View {
        let single = steps.count == 1
        let canOpen = !single || !steps[0].detail.isEmpty
        VStack(alignment: .leading, spacing: 6) {
            if canOpen {
                Button { open.toggle() } label: {
                    HStack(spacing: 5) {
                        Text(single ? steps[0].text : "\(steps.count) steps").font(single ? mono() : inter(12.5)).lineLimit(1)
                        Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold)).rotationEffect(.degrees(open ? 90 : 0))
                    }
                    .foregroundStyle(Ink.faint).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            } else {
                Text(steps[0].text).font(mono()).foregroundStyle(Ink.faint).lineLimit(1)
            }
            if open {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                        VStack(alignment: .leading, spacing: 4) {
                            if !single {
                                if step.detail.isEmpty {
                                    Text(step.text).font(mono(12)).foregroundStyle(Ink.muted).textSelection(.enabled)
                                } else {
                                    Button {
                                        if openSteps.contains(index) { openSteps.remove(index) } else { openSteps.insert(index) }
                                    } label: {
                                        HStack(alignment: .top, spacing: 5) {
                                            Image(systemName: "chevron.right").font(.system(size: 8.5, weight: .bold))
                                                .rotationEffect(.degrees(openSteps.contains(index) ? 90 : 0))
                                            Text(step.text).font(mono(12)).multilineTextAlignment(.leading)
                                        }.foregroundStyle(Ink.muted).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain())
                                }
                            }
                            if !step.detail.isEmpty && (single || openSteps.contains(index)) {
                                Text(step.detail).font(mono(11.5)).foregroundStyle(Ink.faint).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading).padding(8)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            }
                        }
                    }
                }.padding(.leading, 8)
            }
        }
    }
}

private struct ChatHistoryTop: PreferenceKey {
    static var defaultValue: CGRect = .null
    static func reduce(value: inout CGRect, nextValue: () -> CGRect) { value = nextValue() }
}

struct ChatScrollPosition: Equatable {
    let nearTop: Bool
    let nearBottom: Bool
    init(offset: CGFloat, content: CGFloat, viewport: CGFloat) {
        nearTop = offset <= 160
        nearBottom = offset + viewport >= content - 80
    }
}

private struct ChatScrollTracking: ViewModifier {
    @Binding var following: Bool
    let loadOlder: () -> Void
    @ViewBuilder func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.defaultScrollAnchor(.bottom, for: .initialOffset)
                .onScrollGeometryChange(for: ChatScrollPosition.self) { geometry in
                    ChatScrollPosition(offset: geometry.contentOffset.y, content: geometry.contentSize.height, viewport: geometry.containerSize.height)
                } action: { _, position in
                    following = position.nearBottom
                    if position.nearTop { loadOlder() }
                }
        } else {
            content
        }
    }
}

struct ChatView: View {
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void
    @State private var opened: Set<Int> = []
    @State private var visibleRow: Int?
    @State private var following = true

    private enum Row: Identifiable {
        case message(ChatEntry), steps(Int, [ChatEntry])
        var id: Int { switch self { case .message(let e): return e.id; case .steps(let id, _): return id } }
    }
    private var rows: [Row] {
        var out: [Row] = []
        for e in s.log {
            if e.who != "tool" { out.append(.message(e)) }
            else if case .steps(let id, let list)? = out.last { out[out.count - 1] = .steps(id, list + [e]) }
            else { out.append(.steps(e.id, [e])) }
        }
        return out
    }

    var body: some View {
        let list = rows
        ScrollViewReader { proxy in
          ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                if s.selectedChat == nil && s.hasOlder {
                    if s.loadingOlder { Spinner().accessibilityLabel("Loading earlier messages") }
                }
                ForEach(list) { row in
                    Group { switch row {
                    case .message(let e): MessageView(e: e, source: s.sourceLabel(e.task), openTask: { s.open(task: $0) }, quoteText: onQuote).equatable()
                    case .steps(let id, let steps):
                        StepsView(steps: steps, open: Binding(get: { opened.contains(id) }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                    } }.id(row.id)
                }
                if s.waiting {
                    HStack(spacing: 8) {
                        Spinner()
                        if !s.activeChatStatus.isEmpty {
                            Text(s.activeChatStatus).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2)
                        }
                    }.padding(.vertical, 3)
                }
                Color.clear.frame(height: 1).id("end")
                    .onAppear { if #unavailable(macOS 15.0) { following = true } }
                    .onDisappear { if #unavailable(macOS 15.0) { following = false } }
            }.scrollTargetLayout()
            .background(GeometryReader { geometry in
                Color.clear.preference(key: ChatHistoryTop.self, value: geometry.frame(in: .named("chatScroll")))
            }).frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 14).frame(maxWidth: .infinity)
          }
          .coordinateSpace(name: "chatScroll")
          .scrollPosition(id: $visibleRow, anchor: .top)
          .modifier(ChatScrollTracking(following: $following, loadOlder: { s.loadOlder() }))
          .scrollIndicators(.never)
          .overlay(alignment: .bottom) {
              if !following && !list.isEmpty {
                  Button {
                      following = true
                      withAnimation { proxy.scrollTo("end", anchor: .bottom) }
                  } label: {
                      Image(systemName: "arrow.down")
                          .font(.system(size: 13, weight: .semibold))
                          .foregroundStyle(Ink.muted)
                          .padding(10)
                          .background(Ink.card, in: Circle())
                  }
                  .buttonStyle(HandPlain())
                  .help("Scroll to latest message")
                  .accessibilityLabel("Scroll to latest message")
                  .padding(.bottom, 8)
              }
          }
          .onPreferenceChange(ChatHistoryTop.self) { frame in
              guard !frame.isNull else { return }
              if #unavailable(macOS 15.0), frame.minY >= -160 { s.loadOlder() }
          }
          .onChange(of: visibleRow) { _, id in
              guard let id, let index = list.firstIndex(where: { $0.id == id }) else { return }
              if index < 5 { s.loadOlder() }
          }
          .onChange(of: s.latestRowId) { _, _ in
              if following { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          }
          .onChange(of: s.ownerSendRevision) { _, _ in
              following = true
              DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) }
          }
          .onChange(of: s.selectedChat) { _, _ in opened = []; following = true; DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
          .onAppear { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
        }
        .overlay {
            if list.isEmpty && !s.waiting {
                VStack(spacing: 10) {
                    Logo(size: 52)
                    if let t = s.task { Text(t.status == "open" ? "Waiting to start…" : t.status.capitalized).font(inter(13)).foregroundStyle(Ink.faint) }
                    else if s.direct { Text("Straight to one agent, no Orchestrator").font(inter(13)).foregroundStyle(Ink.faint) }
                }
            }
        }
    }
}

final class ChatTextView: NSTextView {
    var submit: () -> Void = {}
    var attach: (URL) -> Void = { _ in }
    var attachmentError: () -> Void = {}

    private func accepts(_ pasteboard: NSPasteboard) -> Bool {
        pasteboard.canReadObject(forClasses: [NSFilePromiseReceiver.self, NSURL.self, NSImage.self], options: nil)
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        accepts(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        accepts(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender)
    }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        accepts(sender.draggingPasteboard) || super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let board = sender.draggingPasteboard
        do {
            if ChatAttachments.receivePromises(board, attach: { [weak self] in self?.attach($0) }, failed: { [weak self] in self?.attachmentError() }) {
                return true
            }
            if let urls = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty {
                for url in urls { attach(try ChatAttachments.copy(url)) }
                return true
            }
            if let image = NSImage(pasteboard: board), let tiff = image.tiffRepresentation,
               let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                attach(try ChatAttachments.save(png, extension: "png"))
                return true
            }
        } catch { attachmentError(); return false }
        return super.performDragOperation(sender)
    }
    override func becomeFirstResponder() -> Bool {
        ReplyTextView.active?.clearSelection()
        return super.becomeFirstResponder()
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 36 && !hasMarkedText() {
            if event.modifierFlags.contains(.shift) { insertNewline(nil) } else {
                submit()
                if !string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    inputContext?.discardMarkedText()
                    string = ""
                    setSelectedRange(NSRange(location: 0, length: 0))
                }
            }
            return
        }
        super.keyDown(with: event)
    }
}
struct ChatEditor: NSViewRepresentable {
    @Binding var text: String
    var focusToken = 0
    var fontSize: CGFloat = 15
    let submit: () -> Void
    let attach: (URL) -> Void
    let attachmentError: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(); let view = ChatTextView()
        view.isRichText = false; view.drawsBackground = false; view.font = .systemFont(ofSize: fontSize); view.textColor = .labelColor
        view.registerForDraggedTypes([.fileURL, .png, .tiff] + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.isVerticallyResizable = true; view.isHorizontallyResizable = false; view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true; view.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        view.setAccessibilityLabel("Message"); view.delegate = context.coordinator
        scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.documentView = view
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let view = scroll.documentView as? ChatTextView else { return }
        if view.string != text {
            view.inputContext?.discardMarkedText()
            view.string = text
            view.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        }
        if context.coordinator.lastFocusToken != focusToken {
            context.coordinator.lastFocusToken = focusToken
            DispatchQueue.main.async { view.window?.makeFirstResponder(view) }
        }
        view.submit = submit
        view.attach = attach
        view.attachmentError = attachmentError
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ChatEditor
        var lastFocusToken = 0
        init(_ parent: ChatEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) { if let view = notification.object as? NSTextView { parent.text = view.string } }
    }
}

struct Composer: View {
    @ObservedObject var s: IdeStore
    @Binding var files: [URL]
    @Binding var quotes: [String]
    var focusToken = 0
    @FocusState private var focus: Bool

    private var home: Bool { s.selectedChat == nil && s.runTarget == "all" && !s.direct }
    private var blank: Bool { s.input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private var prompt: String {
        if s.selectedChat != nil { return "Steer or reply…" }
        return s.inFolder ? "Ask or delegate in \(s.folderTitle)…" : "Ask or delegate anything…"
    }
    private var choices: [ProviderInfo] { if s.inFolder { return s.providers }; let ready = s.providers.filter(\.signedIn); return ready.isEmpty ? s.providers : ready }
    private var modelSummary: String {
        [s.currentProvider?.label, s.activeModel.isEmpty ? nil : s.activeModel, s.mode == "plan" ? "Plan" : nil].compactMap { $0 }.joined(separator: " · ")
    }
    static func effortLabel(_ id: String) -> String {
        switch id {
        case "low": return "Low"
        case "medium": return "Medium"
        case "high": return "High"
        case "xhigh": return "Extra high"
        default: return "Effort"
        }
    }
    static func modelOptionLabel(_ model: String, defaultModel: String) -> String {
        model == defaultModel && !defaultModel.isEmpty ? "\(model) (default)" : model
    }
    static func effortOptionLabel(_ id: String, defaultEffort: String) -> String {
        let label = effortLabel(id)
        return id == defaultEffort && !defaultEffort.isEmpty ? "\(label) (default)" : label
    }
    private var effortSummary: String { Self.effortLabel(s.activeEffort) }
    static func mergeRestoredDraft(_ failed: String, current: String) -> String {
        guard !failed.isEmpty else { return current }
        return current.isEmpty ? failed : "\(failed)\n\(current)"
    }
    static func formatMessage(draft: String, quotes: [String]) -> String {
        var sections: [String] = []
        for raw in quotes {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            sections.append(trimmed.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n"))
        }
        let body = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !body.isEmpty { sections.append(body) }
        return sections.joined(separator: "\n\n")
    }
    static func extractQuote(_ part: String) -> String? {
        let lines = part.components(separatedBy: "\n")
        guard !lines.isEmpty, lines.allSatisfy({ $0 == ">" || $0.hasPrefix("> ") }) else { return nil }
        return lines.map { $0.hasPrefix("> ") ? String($0.dropFirst(2)) : "" }.joined(separator: "\n")
    }
    private func send() {
        guard !blank else { return }
        let text = s.input, batch = files, sentQuotes = quotes
        let composed = Self.formatMessage(draft: text, quotes: sentQuotes)
        s.input = ""
        files.removeAll { batch.contains($0) }
        quotes.removeAll { sentQuotes.contains($0) }
        Task {
            if !(await s.send(composed, files: batch)) {
                s.input = Self.mergeRestoredDraft(text, current: s.input)
                files.insert(contentsOf: batch.filter { !files.contains($0) }, at: 0)
                quotes.insert(contentsOf: sentQuotes.filter { !quotes.contains($0) }, at: 0)
            }
        }
    }
    private func chooseFiles() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = false; panel.allowsMultipleSelection = true
        panel.begin { response in if response == .OK { files.append(contentsOf: panel.urls) } }
    }

    var body: some View {
        VStack(spacing: 8) {
            // On Hive's own chat, whatever is waiting on you sits right above the box: one click to answer it.
            if home && !s.dashboard {
                ForEach(s.sessions.map(\.focus).filter { $0.status == "needs" }.prefix(2)) { t in
                    Button { s.open(task: t.id) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack { Tag(text: t.harness); Text(t.title).font(inter(13.5, .semibold)).lineLimit(1) }
                            Text(t.needsSummary.isEmpty ? "Needs you" : t.needsSummary).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(3).multilineTextAlignment(.leading)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                        .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.alertLine)).contentShape(Rectangle())
                    }.buttonStyle(HandPlain())
                }
            } else if let t = s.task, t.status == "needs", !t.needsSummary.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    if !t.why.isEmpty { Text(t.why).font(inter(13.5, .medium)).foregroundStyle(Ink.text).lineSpacing(3) }
                    if !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24))) {
                        Text(t.need).font(inter(13)).foregroundStyle(t.why.isEmpty ? Ink.text : Ink.muted).lineSpacing(3)
                    }
                }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                    .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.alertLine))
            }
            VoiceStatus(target: .composer)
            VStack(spacing: 4) {
                if !quotes.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(quotes.enumerated()), id: \.offset) { i, quote in
                            HStack(alignment: .top, spacing: 8) {
                                RoundedRectangle(cornerRadius: 1.5).fill(Ink.honey).frame(width: 3)
                                Text(quote).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(3)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                Button { quotes.remove(at: i) } label: {
                                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                                }.buttonStyle(HandPlain()).help("Remove quote")
                            }
                            .padding(.horizontal, 10).padding(.vertical, 7)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 10))
                        }
                    }.padding(.bottom, 4)
                }
                if !files.isEmpty {
                    ScrollView(.horizontal) { HStack { ForEach(Array(files.enumerated()), id: \.offset) { i, url in
                        HStack(alignment: .top) { AttachmentPreview(path: url.path, compact: true); Button { files.remove(at: i) } label: { Image(systemName: "xmark") }.buttonStyle(HandPlain()).help("Remove attachment") }.padding(6).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
                    } } }
                }
                ChatEditor(text: $s.input, focusToken: focusToken, submit: send, attach: { files.append($0) }, attachmentError: { s.statusNote = "Couldn't read dropped picture" }).frame(height: 74).overlay(alignment: .topLeading) { if s.input.isEmpty { Text(prompt).font(inter(15)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false) } }
                HStack(spacing: 10) {
                    Button(action: chooseFiles) { Image(systemName: "paperclip") }.buttonStyle(HandPlain()).help("Attach pictures or files")
                    VoiceMic(target: .composer)
                    folderPill
                    modelMenu
                    effortMenu
                    Spacer()
                    Button(action: send) {
                        Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.faint : Ink.onHoney)
                            .frame(width: 30, height: 30).background(blank ? Ink.on : Ink.honey, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(blank).help("Send")
                }
            }
            .padding(.leading, 16).padding(.trailing, 9).padding(.top, 13).padding(.bottom, 9)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 22)).overlay(RoundedRectangle(cornerRadius: 22).strokeBorder(Ink.strong))
        }
        .frame(maxWidth: 760).padding(.horizontal, 28).padding(.bottom, 20).frame(maxWidth: .infinity)
        .onAppear { focus = true }.onChange(of: s.selectedChat) { _, _ in focus = true }
    }

    // Optional folder attachment right on the unified Home composer (defaults to no folder; attaching one runs directly in that repo).
    @ViewBuilder private var folderPill: some View {
        let starting = s.selectedChat == nil
        let folder = s.inFolder ? s.activeCwd : s.task.flatMap { t in s.projects.first { $0.slug == t.project }?.path } ?? ""
        let path = (folder as NSString).abbreviatingWithTildeInPath
        if starting || !folder.isEmpty {
            HStack(spacing: 6) {
                Button { if starting { s.addProjectFolder() } } label: {
                    HStack(spacing: 5) {
                        Image(systemName: folder.isEmpty ? "plus" : "folder").font(.system(size: 11, weight: .semibold))
                        Text(folder.isEmpty ? "Folder" : path.count > 38 ? "\(path.prefix(12))…\(path.suffix(24))" : path).font(inter(12.5)).lineLimit(1)
                    }.contentShape(Rectangle())
                }.buttonStyle(HandPlain()).disabled(!starting).help(starting ? "Attach a folder for direct coding" : folder)
                if starting && !folder.isEmpty {
                    Button { s.openHive() } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Detach folder")
                }
            }
            .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 26)
            .background(Ink.hover, in: Capsule())
        }
    }

    private var modelMenu: some View {
        Menu {
            Picker("AI", selection: $s.provider) { ForEach(choices) { Text($0.label).tag($0.id) } }.pickerStyle(.inline).disabled((s.selectedChat ?? 0) < 0)
            Picker("Model", selection: Binding(get: { s.activeModel }, set: { s.model = ($0 == s.defaultModel ? "" : $0) })) {
                if s.modelChoices.isEmpty { Text("Loading models…").tag("") }
                ForEach(s.modelChoices, id: \.self) { m in
                    Text(Self.modelOptionLabel(m, defaultModel: s.defaultModel)).tag(m)
                }
            }.pickerStyle(.inline)
            if s.inFolder, let f = s.selectedFile ?? s.selectedChange { Divider(); Button("Mention \((f as NSString).lastPathComponent)") { s.input += (s.input.isEmpty ? "" : " ") + "@\(f) " } }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 12, weight: .medium))
                if !modelSummary.isEmpty { Text(modelSummary).font(inter(12.5)) }
            }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor().help("AI and model")
    }

    private var effortMenu: some View {
        Menu {
            Picker("Effort", selection: Binding(get: { s.activeEffort.isEmpty ? "default" : s.activeEffort }, set: { s.effort = ($0 == s.defaultEffort ? "default" : $0) })) {
                if s.defaultEffort.isEmpty { Text("Default").tag("default") }
                ForEach(["low", "medium", "high", "xhigh"], id: \.self) { id in
                    Text(Self.effortOptionLabel(id, defaultEffort: s.defaultEffort)).tag(id)
                }
            }.pickerStyle(.inline)
        } label: {
            HStack(spacing: 4) {
                Image(systemName: "gauge.medium").font(.system(size: 12, weight: .medium))
                Text(effortSummary).font(inter(12.5))
            }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor().help("Reasoning effort")
    }
}

// MARK: - Folder tools (only when working in a folder, and only when opened)

struct FolderPane: View {
    @ObservedObject var s: IdeStore

    private func tab(_ title: String, _ i: Int) -> some View { tabButton(title, on: s.rightTab == i) { s.rightTab = i } }
    private func tone(_ line: Substring) -> Color {
        if ["@@", "+++", "---", "diff ", "index "].contains(where: line.hasPrefix) { return Ink.faint }
        return line.hasPrefix("+") ? Ink.good : line.hasPrefix("-") ? Ink.alert : Ink.muted
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 2) {
                tab(s.gitChanges.isEmpty ? "Changes" : "Changes \(s.gitChanges.count)", 0); tab("Files", 1)
                Spacer()
                Menu {
                    Button("Pull") { s.runGit("pull") }; Button("Push") { s.runGit("push") }; Button("Open pull request") { s.runGit("pr") }
                    Divider(); Button("Switch branch…") { s.branchInput = ""; s.showBranchSheet = true }
                } label: {
                    HStack(spacing: 5) { Image(systemName: "arrow.triangle.branch").font(.system(size: 11.5, weight: .medium)); Text(s.gitBranch.isEmpty ? "Branch" : s.gitBranch).font(inter(12.5)).lineLimit(1) }
                        .foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
                }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
            }.padding(.horizontal, 12).frame(height: 44)
            if s.rightTab == 0 { changes } else { files }
        }.background(Ink.side)
    }

    @ViewBuilder private var changes: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(s.gitChanges, id: \.1) { kind, path in
                    HStack(spacing: 8) {
                        Text(kind == "??" ? "A" : kind).font(mono(11.5)).foregroundStyle(kind.contains("D") ? Ink.alert : kind == "??" || kind.contains("A") ? Ink.good : Ink.honey).frame(width: 16)
                        Text(path).font(inter(13)).lineLimit(1).truncationMode(.head)
                        Spacer(minLength: 4)
                        if s.selectedChange == path { IconButton(icon: "arrow.uturn.backward", help: "Discard this change") { s.runGit("revert", arg: path); s.selectedChange = nil } }
                    }
                    .padding(.horizontal, 10).frame(height: 32).background(s.selectedChange == path ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                    .onTapGesture { s.selectedChange = path; s.refreshWorkspace() }.handCursor()
                }
            }.padding(.horizontal, 8)
        }.frame(maxHeight: 190)
        Hair()
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(Array(s.diffText.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
                    Text(line).font(mono(11.5)).foregroundStyle(tone(line)).frame(maxWidth: .infinity, alignment: .leading)
                }
            }.padding(12).textSelection(.enabled)
        }.frame(maxHeight: .infinity)
        Hair()
        HStack(spacing: 8) {
            Field(prompt: "What changed?", text: $s.commitMsg) { commit() }
            Button("Commit") { commit() }.buttonStyle(Pill(primary: true))
        }.padding(12)
    }
    private func commit() { s.runGit("commit", arg: s.commitMsg); s.commitMsg = "" }

    @ViewBuilder private var files: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(s.files, id: \.self) { f in
                    Text(f).font(inter(13)).lineLimit(1).truncationMode(.head).frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 10).frame(height: 30).background(s.selectedFile == f ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                        .onTapGesture { s.openFile(f) }.handCursor()
                }
            }.padding(.horizontal, 8)
        }.frame(maxHeight: s.selectedFile == nil ? .infinity : 220)
        if s.selectedFile != nil {
            Hair()
            ScrollView { Text(s.filePreview).font(mono(11.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(12) }.frame(maxHeight: .infinity)
        }
    }
}

struct TerminalPane: View {
    @ObservedObject var s: IdeStore
    @FocusState private var focus: Bool
    var body: some View {
        VStack(spacing: 0) {
            Hair()
            ScrollView { Text(s.termLog).font(mono()).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 18).padding(.top, 12) }
                .defaultScrollAnchor(.bottom).frame(height: 150)
            HStack(spacing: 8) {
                Text("$").font(mono(12.5)).foregroundStyle(Ink.honey)
                TextField("", text: $s.termInput).textFieldStyle(.plain).font(mono(12.5)).focused($focus).onSubmit { s.runTerminalCommand() }
            }.padding(.horizontal, 18).padding(.vertical, 11)
        }.background(Ink.side).onAppear { focus = true }
    }
}

struct BranchSheet: View {
    @ObservedObject var s: IdeStore
    private func go(create: Bool) {
        let b = s.branchInput.trimmingCharacters(in: .whitespaces)
        if !b.isEmpty { s.runGit("checkout", arg: b, create: create) }
        s.showBranchSheet = false
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Switch branch").font(inter(16, .semibold))
            Field(prompt: "Branch name", text: $s.branchInput) { go(create: false) }.frame(width: 320)
            HStack(spacing: 8) {
                Button("Cancel") { s.showBranchSheet = false }.buttonStyle(Pill())
                Spacer()
                Button("New branch") { go(create: true) }.buttonStyle(Pill())
                Button("Switch") { go(create: false) }.buttonStyle(Pill(primary: true))
            }
        }.padding(22).background(Ink.bg).foregroundStyle(Ink.text).preferredColorScheme(.dark)
    }
}

// MARK: - Pages

struct PageColumn<Content: View>: View {
    var maxWidth: CGFloat = 720
    @ViewBuilder let content: Content
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: maxWidth, alignment: .leading).padding(.horizontal, 28).padding(.top, 6).padding(.bottom, 30).frame(maxWidth: .infinity)
        }
    }
}

struct RulesPage: View {
    @ObservedObject var s: IdeStore
    @State private var confirm: Int? = nil
    @State private var tab = 0
    @State private var selectedScope: String? = nil
    @State private var query = ""

    init(s: IdeStore) {
        self.s = s; _query = State(initialValue: s.searchResult)
        _tab = State(initialValue: s.rules.contains { "r\($0.id)" == s.searchResult && $0.isExtension } ? 1 : 0)
    }
    private var agentRules: [RuleItem] { s.rules.filter { !$0.isExtension } }
    private var siteTweaks: [RuleItem] { s.rules.filter { $0.isExtension } }
    private var activeRules: [RuleItem] { tab == 0 ? agentRules : siteTweaks }
    private var scopeSummary: [(scope: String, count: Int)] { Self.scopeSummary(activeRules) }
    private var effectiveScope: String? {
        guard let sc = selectedScope, scopeSummary.contains(where: { $0.scope == sc }) else { return nil }
        return sc
    }
    private var groups: [(scope: String, rules: [RuleItem])] { Self.organize(activeRules, scope: effectiveScope, query: query) }
    private var addPrompt: String {
        guard let sc = effectiveScope, !sc.isEmpty else { return "Something Hive should always do" }
        return "Add a rule for \(IdeStore.scopeName(sc))"
    }

    static func scopeSummary(_ rules: [RuleItem]) -> [(scope: String, count: Int)] {
        Dictionary(grouping: rules, by: \.scope).map { ($0.key, $0.value.count) }.sorted { a, b in
            if a.0.isEmpty != b.0.isEmpty { return a.0.isEmpty }
            if a.1 != b.1 { return a.1 > b.1 }
            return IdeStore.scopeName(a.0).localizedCaseInsensitiveCompare(IdeStore.scopeName(b.0)) == .orderedAscending
        }
    }

    static func organize(_ rules: [RuleItem], scope: String?, query: String) -> [(scope: String, rules: [RuleItem])] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = rules.filter { r in
            if let sc = scope, r.scope != sc { return false }
            if q.isEmpty { return true }
            return r.text.lowercased().contains(q)
                || IdeStore.scopeName(r.scope).lowercased().contains(q)
                || r.scope.lowercased().contains(q)
                || "r\(r.id)".contains(q)
        }
        return Dictionary(grouping: filtered, by: \.scope).map { ($0.key, $0.value) }.sorted { a, b in
            if a.0.isEmpty != b.0.isEmpty { return a.0.isEmpty }
            if a.1.count != b.1.count { return a.1.count > b.1.count }
            return IdeStore.scopeName(a.0).localizedCaseInsensitiveCompare(IdeStore.scopeName(b.0)) == .orderedAscending
        }
    }

    private func tabBtn(_ title: String, _ count: Int, _ idx: Int) -> some View {
        Button { tab = idx; selectedScope = nil; confirm = nil } label: {
            HStack(spacing: 6) {
                Text(title).font(inter(13, tab == idx ? .semibold : .medium))
                if count > 0 { Text("\(count)").font(inter(11.5)).foregroundStyle(tab == idx ? Ink.onHoney : Ink.faint).padding(.horizontal, 6).padding(.vertical, 1).background(tab == idx ? Ink.honey : Ink.hover, in: Capsule()) }
            }
            .foregroundStyle(tab == idx ? Ink.text : Ink.muted)
            .padding(.horizontal, 12).frame(height: 30)
            .background(tab == idx ? Ink.on : Color.clear, in: Capsule()).contentShape(Capsule())
        }.buttonStyle(HandPlain())
    }

    private func ruleCard(_ r: RuleItem) -> some View {
        let trigs = r.triggers, hasCheck = !r.checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("R\(r.id)").font(mono(11)).foregroundStyle(Ink.faint)
                Text(IdeStore.scopeName(r.scope)).font(mono(11)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.middle)
                    .padding(.horizontal, 7).padding(.vertical, 2).background(Ink.hover, in: Capsule())
                Spacer(minLength: 4)
                DeleteButton(armed: confirm == r.id) { if confirm == r.id { s.deleteRule(r.id); confirm = nil } else { confirm = r.id } }
            }
            Text(r.text).font(inter(13.5)).foregroundStyle(Ink.text).lineSpacing(3).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            Spacer(minLength: 0)
            if !trigs.isEmpty || r.hits > 0 || r.fails > 0 || (!r.isExtension && !hasCheck) {
                HStack(spacing: 5) {
                    ForEach(trigs, id: \.self) { t in
                        let isCheck = t == "check script"
                        let help = isCheck ? r.checkCmd : (t == "always" ? "Applies on every prompt in scope" : r.whenJson)
                        let tag = Tag(text: t, color: isCheck ? Ink.good : Ink.muted, fill: isCheck ? Ink.goodBg : Ink.hover)
                            .truncationMode(.middle).help(help)
                        if t.hasPrefix("path: ") || t.hasPrefix("kw: ") { tag } else { tag.fixedSize() }
                    }
                    Spacer(minLength: 4)
                    if r.hits > 0 {
                        Tag(text: "\(r.hits) hit\(r.hits == 1 ? "" : "s")", color: Ink.faint, fill: Ink.hover).fixedSize()
                            .help("Matched \(r.hits) time\(r.hits == 1 ? "" : "s")")
                    } else if !r.isExtension && !hasCheck && r.fails == 0 {
                        Text("unused").font(inter(11, .medium)).foregroundStyle(Ink.faint)
                            .padding(.horizontal, 7).padding(.vertical, 2).overlay(Capsule().strokeBorder(Ink.line))
                            .fixedSize().help("No recorded rule hits yet")
                    }
                    if r.fails > 0 {
                        Tag(text: "\(r.fails) fail\(r.fails == 1 ? "" : "s")", color: Ink.alert, fill: Ink.alertBg).fixedSize()
                            .help("Failed \(r.fails) time\(r.fails == 1 ? "" : "s")")
                    }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
    }

    private let gridColumns = [GridItem(.adaptive(minimum: 290, maximum: .infinity), spacing: 12, alignment: .top)]

    var body: some View {
        PageColumn(maxWidth: 1120) {
            HStack(spacing: 8) {
                tabBtn("Agent rules", agentRules.count, 0)
                tabBtn("Meta-extension", siteTweaks.count, 1)
                Spacer(minLength: 8)
                FilterField(prompt: "Filter rules…", text: $query)
            }.padding(.bottom, 12)
            if tab == 0 {
                HStack(spacing: 8) {
                    Field(prompt: addPrompt, text: $s.ruleInput) { s.addRule(scope: effectiveScope ?? "") }
                    Field(prompt: "Check command (optional)", text: $s.ruleCheck) { s.addRule(scope: effectiveScope ?? "") }.frame(width: 230)
                    Button("Add") { s.addRule(scope: effectiveScope ?? "") }.buttonStyle(Pill(primary: true))
                }.padding(.bottom, 10)
            }
            if scopeSummary.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        filterPill("All", count: activeRules.count, active: effectiveScope == nil) { selectedScope = nil; confirm = nil }
                        ForEach(scopeSummary, id: \.scope) { item in
                            filterPill(IdeStore.scopeName(item.scope), count: item.count, active: effectiveScope == item.scope) {
                                selectedScope = effectiveScope == item.scope ? nil : item.scope; confirm = nil
                            }
                        }
                    }.padding(.vertical, 2)
                }.padding(.bottom, 6)
            }
            if groups.isEmpty {
                Text(!query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "No matching rules." : (tab == 0 ? "No agent rules yet." : "No browser Meta-extensions yet."))
                    .font(inter(13.5)).foregroundStyle(Ink.faint).padding(.top, 18)
            }
            ForEach(groups, id: \.scope) { group in
                SectionLabel(text: IdeStore.scopeName(group.scope), count: group.rules.count).padding(.leading, -6)
                LazyVGrid(columns: gridColumns, alignment: .leading, spacing: 12) {
                    ForEach(group.rules) { r in ruleCard(r) }
                }.padding(.bottom, 6)
            }
        }
    }
}

// Ideas: one calm centered column holding only your capture box and your notes. Agents live in their own tab.
struct HomeView: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        let open = s.notes.filter { $0.status != "done" }, waiting = open.filter { $0.status == "open" }.count
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .top, spacing: 8) {
                    ChatEditor(text: $s.idea, focusToken: 1, fontSize: 19, submit: save, attach: { s.idea += (s.idea.isEmpty ? "" : " ") + $0.path }, attachmentError: {})
                        .frame(height: 64)
                        .overlay(alignment: .topLeading) {
                            if s.idea.isEmpty { Text("Capture an idea, thought, or note…").font(.system(size: 19)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false) }
                        }
                    VoiceMic(target: .idea)
                }
                VoiceStatus(target: .idea)
                Text("Return saves it quietly to your Idea Space · Shift-Return adds a line").font(inter(12)).foregroundStyle(Ink.faint).padding(.leading, 5).padding(.vertical, 8)
                if waiting >= 4 {
                    HStack {
                        Text("\(waiting) open ideas").font(inter(12, .semibold)).foregroundStyle(Ink.faint)
                        Spacer()
                        Button("Organize") { s.organizeNotes() }.buttonStyle(Pill()).help("Ask Hive to cluster your ideas into clean structured objects")
                    }.padding(.vertical, 6)
                }
                ForEach(open) { NoteRow(n: $0, s: s) }
                if open.isEmpty {
                    Text("Your ideas stay yours here. Hand one to an agent only when you want help.").font(inter(14)).foregroundStyle(Ink.faint).padding(.top, 12)
                }
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 30).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
    }

    private func save() {
        let text = s.idea
        s.idea = ""
        Task { if !(await s.saveNote(text)) { s.idea = Composer.mergeRestoredDraft(text, current: s.idea) } }
    }
}

// Agents: + New Agent / + Folder, who needs you (why and what it needs), who is working, and finished work folded into one Digest line.
struct AgentsPage: View {
    @ObservedObject var s: IdeStore
    @State private var digest = false
    var body: some View {
        let sessions = s.sessions, needs = sessions.filter { $0.focus.status == "needs" }, working = sessions.filter { $0.focus.status == "working" }
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Button("+ New Agent") { s.newAgent() }.buttonStyle(Pill()).help("Ask Hive's Orchestrator to start something")
                    Button("+ Folder") { s.addProjectFolder() }.buttonStyle(Pill()).help("Start a coding session in a folder")
                }.padding(.horizontal, 4)
                if !s.approvals.isEmpty || !needs.isEmpty {
                    SectionLabel(text: "Needs You")
                    ForEach(s.approvals) { ApprovalCard(a: $0, s: s) }
                    ForEach(needs) { agentRow($0.focus) }
                }
                if !working.isEmpty {
                    SectionLabel(text: "Active Now")
                    ForEach(working) { agentRow($0.focus) }
                }
                if s.approvals.isEmpty && needs.isEmpty && working.isEmpty {
                    Text("No agents running. Hand any idea to one when you want help.").font(inter(14)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.top, 14)
                }
                digestFooter(paused: sessions.filter { IdeStore.pending.contains($0.focus.status) }, done: sessions.filter { $0.focus.status == "done" }, checked: s.notes.filter { $0.status == "done" })
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 30).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
    }

    @ViewBuilder private func digestFooter(paused: [BoardSession], done: [BoardSession], checked: [ObjectItem]) -> some View {
        let parts = [paused.isEmpty ? nil : "\(paused.count) paused", done.isEmpty ? nil : "\(done.count) finished",
                     checked.isEmpty ? nil : "\(checked.count) idea\(checked.count == 1 ? "" : "s") done"].compactMap { $0 }
        if !parts.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                Hair()
                Button { digest.toggle() } label: {
                    HStack {
                        Text(parts.joined(separator: " · ")).font(inter(12.5)).foregroundStyle(Ink.faint)
                        Spacer()
                        Text("Digest \(digest ? "▴" : "▾")").font(inter(12.5, .medium)).foregroundStyle(Ink.muted)
                    }.padding(.vertical, 12).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
                if digest {
                    if !paused.isEmpty { SectionLabel(text: "Paused"); ForEach(paused) { digestRow($0.focus, paused: true) } }
                    if !done.isEmpty { SectionLabel(text: "Finished"); ForEach(done.prefix(12)) { digestRow($0.focus, paused: false) } }
                    if !checked.isEmpty { SectionLabel(text: "Checked-off ideas"); ForEach(checked.prefix(20)) { NoteRow(n: $0, s: s) } }
                }
            }.padding(.top, 28)
        }
    }

    private func digestRow(_ t: TaskItem, paused: Bool) -> some View {
        HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                HStack(spacing: 8) {
                    Text(t.title).font(inter(13)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 6)
                    Tag(text: t.harness).fixedSize()
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                }.frame(minHeight: 34).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(t.outcome.isEmpty ? t.title : t.outcome)
            if paused { Button("Done") { s.settleTask(t.id) }.buttonStyle(Pill()).help("Close task #\(t.id)") }
        }.padding(.horizontal, 10)
    }

    // One live agent: harness, project and a single line of what it is doing; one that needs you says both why and what it needs.
    private func agentRow(_ t: TaskItem) -> some View {
        let warn = t.status == "needs", line = [t.progress, t.lastLog, t.quote].first { !$0.isEmpty } ?? ""
        let showNeed = !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24)))
        return Button { s.open(task: t.id) } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    if t.status == "working" { Spinner() }
                    Text(t.title).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint)
                }
                if warn {
                    if !t.why.isEmpty { Text(t.why).font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(3) }
                    if showNeed { Text(t.need).font(inter(12.5)).foregroundStyle(Ink.honey).lineLimit(3) }
                    if t.why.isEmpty && t.need.isEmpty { Text("Needs your confirmation").font(inter(12.5)).foregroundStyle(Ink.honey) }
                } else if !line.isEmpty {
                    Text(line).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                }
                HStack(spacing: 6) { Tag(text: t.harness).fixedSize(); if !t.project.isEmpty { Tag(text: t.project) } }
            }
            .multilineTextAlignment(.leading).padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
            .background(warn ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(warn ? Ink.alertLine : Ink.line)).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).help(t.title)
    }
}

// One informal note: its words, when, and three quiet actions on hover (Done, Hand to Agent, Remove).
struct NoteRow: View {
    let n: ObjectItem
    @ObservedObject var s: IdeStore
    @State private var over = false
    @State private var armed = false
    var body: some View {
        let done = n.status == "done", handed = n.status == "handed"
        VStack(alignment: .leading, spacing: 5) {
            Text(n.text).font(inter(15)).foregroundStyle(done || handed ? Ink.muted : Ink.text).strikethrough(done, color: Ink.faint)
                .lineSpacing(3).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 8) {
                Text(IdeStore.ago(s.now, n.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                if !n.scope.isEmpty { Tag(text: n.scope.hasPrefix("project:") ? String(n.scope.dropFirst(8)) : IdeStore.scopeName(n.scope)) }
                if handed {
                    Button { s.openNote(n) } label: { Text("Handed to Hive ›").font(inter(12, .medium)).foregroundStyle(Ink.link).contentShape(Rectangle()) }.buttonStyle(HandPlain())
                }
                Spacer(minLength: 8)
                if over || armed {
                    if done { action("Reopen") { Task { await s.setNote(n, status: "open") } } }
                    else { action("✓ Done") { Task { await s.setNote(n, status: "done") } } }
                    if !done && !handed { action("→ Hand to Agent") { s.handNote(n) } }
                    DeleteButton(armed: armed) {
                        if armed { s.deleteObject(n.id) } else { armed = true; Task { try? await Task.sleep(for: .seconds(3)); armed = false } }
                    }.help("Remove note")
                }
            }.frame(height: 26)
        }
        .padding(.vertical, 11).padding(.horizontal, 4).contentShape(Rectangle()).onHover { over = $0 }
        .overlay(alignment: .top) { Hair() }
    }
    private func action(_ title: String, _ tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            Text(title).font(inter(12, .medium)).foregroundStyle(Ink.text).padding(.horizontal, 9).frame(height: 24).background(Ink.hover, in: Capsule()).contentShape(Capsule())
        }.buttonStyle(HandPlain())
    }
}

struct ObjectiveDashboardView: View {
    let t: TaskItem
    @State private var loading = true
    @State private var showSpinner = false
    private var updates: [String] {
        var seen = Set([t.quote, t.why, t.need, t.needsSummary, t.progress, t.outcome, ""]), result: [String] = []
        for e in s.log.reversed() where ["progress", "agent", "done", "needs you", "hive"].contains(e.who) {
            let text = IdeStore.summary(e.text)
            if seen.insert(text).inserted { result.append(text) }
            if result.count == 5 { break }
        }
        return result
    }
    @ObservedObject var s: IdeStore
    var body: some View {
        let sessionTasks = s.sessions.first { $0.id == t.groupKey }?.tasks ?? [t]
        let latest = [t.status == "needs" ? t.needsSummary : "", t.outcome, t.progress, t.lastLog].first { !$0.isEmpty } ?? ""
        let proof = t.proofStrip
        PageColumn(maxWidth: t.hasView ? 1180 : 840) {
            Card {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Tag(text: t.harness).fixedSize()
                        if !t.project.isEmpty { Tag(text: t.project) }
                        TaskStatus(t: t)
                        Spacer()
                        Text("Updated \(IdeStore.ago(s.now, t.updated))").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    if t.hasView {
                        TaskDashboard(id: t.id, version: t.viewRev > 0 ? t.viewRev : t.updated, loading: $loading)
                            .background(Ink.bg)
                            .overlay { if showSpinner { Spinner() } }
                            .task(id: loading) {
                                showSpinner = false
                                if loading {
                                    try? await Task.sleep(for: .milliseconds(150))
                                    if !Task.isCancelled { showSpinner = true }
                                }
                            }
                            .containerRelativeFrame(.vertical) { height, _ in max(240, height - (proof.line.isEmpty ? 110 : 140)) }
                    } else {
                        Text(t.quote.isEmpty ? t.title : t.quote).font(inter(14.5)).lineSpacing(3).lineLimit(5).textSelection(.enabled)
                        if !latest.isEmpty { Text(latest).font(inter(13.5, .medium)).foregroundStyle(Ink.honey).lineLimit(4) }
                    }
                    if !proof.line.isEmpty {
                        Hair().padding(.top, 2)
                        HStack(spacing: 6) {
                            Text(proof.line).font(inter(12).monospacedDigit())
                                .foregroundStyle(t.checksFailed > 0 || t.toolErrors > 0 ? Ink.alert : Ink.muted)
                                .lineLimit(1).truncationMode(.tail)
                            Spacer(minLength: 0)
                        }.help(proof.help)
                    }
                }.padding(18)
            }
            if !sessionTasks.isEmpty {
                SectionLabel(text: "Session tasks", count: sessionTasks.count).padding(.leading, -6)
                Card {
                    ForEach(sessionTasks) { item in
                        let done = item.status == "done"
                        let detail = done && !item.outcome.isEmpty ? item.outcome : item.progress
                        HStack(spacing: 8) {
                            Button { s.settleTask(item.id) } label: {
                                Image(systemName: done ? "checkmark.circle.fill" : "circle").font(.system(size: 16))
                                    .foregroundStyle(done ? Ink.good : Ink.faint).frame(width: 24, height: 24).contentShape(Rectangle())
                            }.disabled(done).accessibilityLabel(done ? "Completed" : "Mark task #\(item.id) done")
                            Button { s.open(task: item.id) } label: {
                                HStack {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(item.title).font(inter(14, .medium)).foregroundStyle(done ? Ink.muted : Ink.text)
                                        if !detail.isEmpty && (item.id != t.id || t.hasView) { Text(detail).font(inter(12.5)).foregroundStyle(Ink.muted) }
                                    }.lineLimit(1)
                                    Spacer()
                                    Text("#\(item.id)").font(mono(11)).foregroundStyle(Ink.faint)
                                }.padding(.vertical, 9).contentShape(Rectangle())
                            }
                        }.buttonStyle(HandPlain()).padding(.horizontal, 10)
                            .background(item.id == t.id ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 12)).padding(3)
                    }
                }
            }
            if !t.hasView {
                HStack {
                    SectionLabel(text: "Recent updates").padding(.leading, -6)
                    Spacer()
                    Button("View full activity") { s.dashboard = false }.buttonStyle(HandPlain()).foregroundStyle(Ink.link).font(inter(12.5))
                }
                Card {
                    ForEach(updates.filter { $0 != latest }, id: \.self) { update in
                        Text(update).font(inter(13.5)).lineLimit(3).lineSpacing(2).textSelection(.enabled)
                            .padding(.horizontal, 16).padding(.vertical, 10)
                    }
                }
            }
        }
    }
}

struct KnowledgePage: View {
    @ObservedObject var s: IdeStore
    @State private var tab: String
    init(s: IdeStore) { self.s = s; _tab = State(initialValue: s.searchResult.isEmpty ? "all" : s.searchResult) }
    @State private var confirmObj: Int? = nil
    var body: some View {
        let baseSecs = ["Facts", "Contacts", "Playbooks"].filter { sec in s.facts.contains { $0.section == sec } }
        let pills = [("all", "All")] + baseSecs.map { ($0.lowercased(), $0) } + s.objectKinds.map { ("obj:\($0.kind)", $0.kind.replacingOccurrences(of: "_", with: " ")) }
        PageColumn(maxWidth: 1040) {
            if pills.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(pills, id: \.0) { k, lbl in
                            Button { tab = k } label: {
                                Text(lbl).font(inter(12.5, tab == k ? .semibold : .medium)).foregroundStyle(tab == k ? Ink.text : Ink.muted)
                                    .padding(.horizontal, 11).frame(height: 28).background(tab == k ? Ink.on : Ink.card, in: Capsule())
                                    .overlay(Capsule().strokeBorder(tab == k ? Ink.strong : Ink.line))
                            }.buttonStyle(HandPlain())
                        }
                    }.padding(.vertical, 2)
                }.padding(.bottom, 6)
            }
            ForEach(["Facts", "Contacts", "Playbooks"], id: \.self) { section in
                let rows = s.facts.filter { $0.section == section }
                if !rows.isEmpty && (tab == "all" || tab == section.lowercased()) {
                    SectionLabel(text: section).padding(.leading, -6)
                    Card {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { i, f in
                            if i > 0 { Hair() }
                            HStack(alignment: .firstTextBaseline, spacing: 14) {
                                Text(f.key).font(inter(14, .medium)).frame(width: 170, alignment: .leading)
                                Text(f.value).font(inter(14)).foregroundStyle(Ink.muted).lineSpacing(3).lineLimit(6).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                        }
                    }
                }
            }
            ForEach(s.objectKinds) { kc in
                let rows = s.objects.filter { $0.kind == kc.kind }
                if !rows.isEmpty && (tab == "all" || tab == "obj:\(kc.kind)") {
                    SectionLabel(text: kc.kind.replacingOccurrences(of: "_", with: " "), count: kc.count).padding(.leading, -6)
                    Card {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { i, o in
                            if i > 0 { Hair() }
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 6) {
                                        Text(o.title.isEmpty ? "#\(o.id)" : o.title).font(inter(14, .medium)).lineLimit(1)
                                        if !o.scope.isEmpty { Tag(text: IdeStore.scopeName(o.scope)) }
                                        Tag(text: o.status)
                                    }
                                    let body = o.kind == "transcript" ? o.text : o.summary
                                    if !body.isEmpty { Text(body).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(o.kind == "transcript" ? 4 : 2).textSelection(.enabled) }
                                }
                                Spacer()
                                if o.kind == "transcript" {
                                    Button("Copy") {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(o.text, forType: .string)
                                    }.buttonStyle(Pill())
                                }
                                if o.hasView { Button("Open view") { s.openObjectView(o.id) }.buttonStyle(Pill()) }
                                DeleteButton(armed: confirmObj == o.id) { if confirmObj == o.id { s.deleteObject(o.id); confirmObj = nil } else { confirmObj = o.id } }
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                        }
                    }
                }
            }
        }
    }
}

// What is installed, then the community Marketplace to find more (agents look there too before building an interface from scratch).
struct AppsPage: View {
    @ObservedObject var s: IdeStore
    @State private var confirm: String? = nil
    @State private var query = ""
    private func note(_ text: String) -> some View { Text(text).font(inter(13.5)).foregroundStyle(Ink.faint).padding(.horizontal, 14).frame(height: 52) }
    private func row(_ a: AppItem, @ViewBuilder actions: () -> some View) -> some View {
        HStack(spacing: 10) {
            Image(systemName: a.kind == "interface" ? "slider.horizontal.3" : "square.grid.2x2").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
            VStack(alignment: .leading, spacing: 4) {
                Text(a.name).font(inter(14, .medium)).lineLimit(1)
                if !a.description.isEmpty { Text(a.description).font(inter(12)).foregroundStyle(Ink.faint).lineLimit(2) }
                if !a.tags.isEmpty { HStack(spacing: 5) { ForEach(a.tags, id: \.self) { Tag(text: $0) } } }
            }
            Spacer()
            actions()
        }.padding(.horizontal, 14).padding(.vertical, 12)
    }
    var body: some View {
        PageColumn {
            HStack(alignment: .firstTextBaseline) {
                SectionLabel(text: "Installed").padding(.leading, -6)
                Spacer()
                Button("Import add-on…") { s.importApp() }.buttonStyle(Pill())
            }
            Card {
                if s.apps.isEmpty { note("Nothing installed yet. Ask Hive to build an app, or pick one from the Marketplace.") }
                ForEach(Array(s.apps.enumerated()), id: \.element.id) { i, a in
                    if i > 0 { Hair() }
                    row(a) {
                        Button("Open") { s.openApp(a.slug) }.buttonStyle(Pill(primary: true))
                        if a.tweakable { Button("Tweak with Agent") { s.tweakApp(a.slug) }.buttonStyle(Pill()) }
                        Button("Share / Export") { s.exportApp(a.slug) }.buttonStyle(Pill())
                        DeleteButton(armed: confirm == a.slug) { if confirm == a.slug { s.deleteApp(a.slug); confirm = nil } else { confirm = a.slug } }
                    }
                }
            }
            HStack(alignment: .firstTextBaseline) {
                SectionLabel(text: "Marketplace").padding(.leading, -6)
                Spacer()
                FilterField(prompt: "Search interfaces and add-ons…", text: $query)
            }.padding(.top, 14)
            Text("Interfaces and add-ons people have shared. Agents look here before building one from scratch.")
                .font(inter(12.5)).foregroundStyle(Ink.faint).padding(.bottom, 8)
            Card {
                let found = s.market ?? []
                if found.isEmpty { note(s.market == nil ? "Looking…" : "Nothing matches yet.") }
                ForEach(Array(found.enumerated()), id: \.element.id) { i, a in
                    if i > 0 { Hair() }
                    row(a) {
                        if a.votes > 0 { Text("▲ \(a.votes)").font(inter(12)).foregroundStyle(Ink.faint) }
                        if s.apps.contains(where: { $0.slug == a.slug }) { Tag(text: "Installed") } else { Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill()) }
                    }
                }
            }
        }
        .task(id: query) {
            try? await Task.sleep(for: .milliseconds(query.isEmpty ? 0 : 250))
            if !Task.isCancelled { s.searchMarket(query) }
        }
    }
}

struct DevicesPage: View {
    @ObservedObject var s: IdeStore
    private func icon(_ kind: String) -> String {
        let k = kind.lowercased()
        return k.contains("phone") || k.contains("android") ? "iphone" : k.contains("browser") ? "globe" : k.contains("vm") || k.contains("server") ? "server.rack" : k.contains("win") ? "pc" : k.contains("wear") ? "applewatch" : "laptopcomputer"
    }
    var body: some View {
        PageColumn {
            SectionLabel(text: "Connect another device").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "link").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Peer-to-peer pairing link").font(inter(14, .medium))
                        Text(s.pairTicket.isEmpty ? "Starting P2P endpoint…" : s.pairTicket).font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    Button("Copy link") { s.copyPairTicket() }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                    Button("New code") { s.loadPairTicket(rotate: true) }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }.onAppear { if s.pairTicket.isEmpty { s.loadPairTicket(rotate: false) } }
            SectionLabel(text: "Browser extension").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "safari").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Safari").font(inter(14, .medium))
                        Text("Comes inside Hive; turn it on once.").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
                Hair()
                HStack(spacing: 12) {
                    Image(systemName: "globe").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Chrome, Edge, or Brave").font(inter(14, .medium))
                        Text("Unzip Hive-Browser.zip, then Load unpacked in Extensions.").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    Button("Chrome Extension") { s.getChromeExtension() }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Hive Server").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "server.rack").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Update Hive Server").font(inter(14, .medium))
                        Text("Updates and restarts Hive Server (not this desktop app).").font(inter(12)).foregroundStyle(Ink.faint)
                        if !s.reinstalling && !s.reinstallResult.isEmpty {
                            Text(s.reinstallResult).font(inter(12.5, .medium)).foregroundStyle(s.reinstallFailed ? Ink.alert : Ink.good)
                                .lineSpacing(2).fixedSize(horizontal: false, vertical: true).textSelection(.enabled).padding(.top, 4)
                        }
                    }
                    Spacer()
                    Button { s.reinstallServer() } label: {
                        HStack(spacing: 6) {
                            if s.reinstalling { Spinner() }
                            Text(s.reinstalling ? "Updating…" : "Update Server")
                        }
                    }.buttonStyle(Pill()).disabled(s.reinstalling)
                }.padding(.horizontal, 14).padding(.vertical, 12)
                if !s.buildChanges.isEmpty {
                    Hair()
                    VStack(alignment: .leading, spacing: 6) {
                        Text(s.buildNote).font(inter(12, .semibold)).foregroundStyle(Ink.faint)
                        ForEach(Array(s.buildChanges.enumerated()), id: \.offset) { _, c in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text("•").foregroundStyle(Ink.honey)
                                Text(c).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                            }
                        }
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                }
            }
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: "powerplug").font(.system(size: 12.5, weight: .medium)).foregroundStyle(Ink.honey)
                Text("Runs locally by default (Zero VM) — leave Hive on an old plugged-in laptop for 24/7 zero-block agents.").font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 11)
            .background(Ink.honeyBg.opacity(0.6), in: RoundedRectangle(cornerRadius: 14)).padding(.top, 10)
            if !s.harnesses.isEmpty {
                HStack(alignment: .firstTextBaseline) {
                    SectionLabel(text: "Connected coding harnesses").padding(.leading, -6)
                    Spacer()
                    Button { s.scanHarnesses(connect: "all") } label: {
                        HStack(spacing: 6) {
                            if s.connectingHarnesses { Spinner() }
                            Text(s.connectingHarnesses ? "Connecting…" : "Connect all")
                        }
                    }.buttonStyle(Pill(primary: true)).disabled(s.connectingHarnesses)
                }
                if !s.connectingHarnesses && !s.connectResult.isEmpty {
                    Text(s.connectResult).font(inter(12.5, .medium)).foregroundStyle(s.connectFailed ? Ink.alert : Ink.good)
                        .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .trailing).padding(.top, 4).padding(.bottom, 8)
                }
                Card {
                    ForEach(Array(s.harnesses.enumerated()), id: \.element.id) { i, h in
                        if i > 0 { Hair() }
                        HStack(spacing: 8) {
                            Text(h.name).font(inter(14, .medium)).foregroundStyle(h.installed ? Ink.text : Ink.faint).lineLimit(1)
                            Spacer()
                            if !h.installed { Text("Not installed").font(inter(12.5)).foregroundStyle(Ink.faint) }
                            if h.mcp { Tag(text: "MCP", color: Ink.good, fill: Ink.goodBg) }
                            if h.hooks { Tag(text: "Hooks", color: Ink.good, fill: Ink.goodBg) }
                            if h.installed && !h.mcp { Button("Connect") { s.scanHarnesses(connect: h.id) }.buttonStyle(Pill()).disabled(s.connectingHarnesses) }
                        }.padding(.horizontal, 14).frame(height: 48)
                    }
                }
            }
            if !s.nodes.isEmpty {
                SectionLabel(text: "Connected devices").padding(.leading, -6)
                Card {
                    ForEach(Array(s.nodes.enumerated()), id: \.element.id) { i, n in
                        if i > 0 { Hair() }
                        HStack(spacing: 12) {
                            Image(systemName: icon(n.kind)).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                            Text(n.name.isEmpty ? n.kind : n.name).font(inter(14, .medium)).lineLimit(1)
                            Spacer()
                            if s.now - n.seen < 90_000 { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) } else { Text(IdeStore.ago(s.now, n.seen)).font(inter(12.5)).foregroundStyle(Ink.faint) }
                        }.padding(.horizontal, 14).frame(height: 48)
                    }
                }
            }
        }.onAppear { s.scanHarnesses(); s.loadChangelog() }
    }
}

// The AI accounts signed in on your Hive Server (VM), plus local tool sharing.
struct AccountsPage: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        PageColumn {
            SectionLabel(text: "On Hive Server").padding(.leading, -6)
            Card {
                ForEach(Array(s.providers.enumerated()), id: \.element.id) { i, p in
                    if i > 0 { Hair() }
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(p.label).font(inter(14, .medium))
                                Text(p.detail).font(inter(12)).foregroundStyle(Ink.faint)
                            }
                            Spacer()
                            if p.signedIn {
                                if p.isDefault { Tag(text: "Default", color: Ink.honey, fill: Ink.honeyBg) }
                                else { Button("Set default") { s.setDefaultProvider(p.id) }.buttonStyle(Pill()) }
                                Tag(text: "Signed in", color: Ink.good, fill: Ink.goodBg)
                            } else if p.installed && p.detail != "Checking…" {
                                Button(p.pending ? "Retry" : "Sign in") { s.loginProvider(p.id) }.buttonStyle(Pill(primary: true))
                            }
                        }
                        if p.pending {
                            HStack(spacing: 10) {
                                if let u = URL(string: p.loginUrl), !p.loginUrl.isEmpty {
                                    Button("Open sign-in page") { NSWorkspace.shared.open(u) }.buttonStyle(Pill())
                                }
                                if !p.loginCode.isEmpty {
                                    Text("Code: \(p.loginCode)").font(mono(13)).foregroundStyle(Ink.honey).textSelection(.enabled)
                                }
                            }
                            if p.needsCode {
                                HStack(spacing: 8) {
                                    Field(prompt: "Paste sign-in code or callback URL…", text: Binding(get: { s.authCodes[p.id] ?? "" }, set: { s.authCodes[p.id] = $0 })) { s.submitAccountCode(p.id) }
                                    Button("Submit") { s.submitAccountCode(p.id) }.buttonStyle(Pill(primary: true))
                                }
                            }
                        }
                        if !p.loginError.isEmpty { Text(p.loginError).font(inter(12)).foregroundStyle(Ink.alert) }
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                }
            }
            Card {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Automatically shares Hive’s rules & tasks with your local coding tools").font(inter(14)).fixedSize(horizontal: false, vertical: true)
                        if !s.connectingHarnesses && !s.connectResult.isEmpty {
                            Text(s.connectResult).font(inter(12.5, .medium)).foregroundStyle(s.connectFailed ? Ink.alert : Ink.good)
                                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        }
                    }
                    Spacer()
                    if synced && !s.connectingHarnesses { Tag(text: "Connected ✓", color: Ink.good, fill: Ink.goodBg) }
                    Button { s.scanHarnesses(connect: "all") } label: {
                        HStack(spacing: 6) {
                            if s.connectingHarnesses { Spinner() }
                            Text(s.connectingHarnesses ? "Connecting…" : synced ? "Re-sync" : "Connect")
                        }
                    }.buttonStyle(Pill()).disabled(s.connectingHarnesses)
                }.padding(.horizontal, 14).padding(.vertical, 11).frame(minHeight: 52)
            }.padding(.top, 12)
        }.onAppear { s.scanHarnesses() }   // Hive connects installed tools on startup; this shows whether they still are
    }
    // Every coding tool installed on this Mac already gets Hive's rules and tasks.
    private var synced: Bool { let local = s.harnesses.filter(\.installed); return !local.isEmpty && local.allSatisfy(\.mcp) }
}

// MARK: - Approvals (the floating guard, and Needs you)

// One thing waiting on you: a rescue (jump to the app, then Done) or a one-way door (approve once, or deny).
struct ApprovalCard: View {
    let a: ApprovalItem
    @ObservedObject var s: IdeStore
    @State private var comment = ""
    @State private var sending = false
    @State private var expanded = false

    private func send(_ action: String) {
        let note = comment.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sending && (action != "comment" || !note.isEmpty) else { return }
        sending = true
        Task {
            if await s.decide(a, action: action, comment: note) { comment = "" }
            sending = false
        }
    }

    var body: some View {
        let task = s.tasks.first { $0.id == a.taskId }
        let detail = [a.detail ?? "", a.targetUrl, a.targetApp].first { !$0.isEmpty }
        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 6) {
                Tag(text: task?.harness ?? "Hive")
                if let project = task?.project, !project.isEmpty { Tag(text: project) }
                Spacer(minLength: 4)
                Tag(text: a.rescue ? "Needs you" : "One-way door", color: Ink.honey, fill: Ink.honeyBg)
            }
            Text(a.taskTitle.isEmpty ? task?.title ?? "Hive" : a.taskTitle).font(inter(14, .semibold)).lineLimit(2)
            if s.deferredApprovals.contains(a.id) {
                Button("Review") { s.deferredApprovals.remove(a.id) }.buttonStyle(Pill())
            } else {
                Text(a.summary).font(inter(13.5)).foregroundStyle(Ink.text).lineSpacing(2).fixedSize(horizontal: false, vertical: true)
                if let detail {
                    DisclosureGroup("Details", isExpanded: $expanded) {
                        ScrollView { Text(detail).font(mono(11.5)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                            .frame(height: 110).padding(8).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8))
                    }.font(inter(12)).foregroundStyle(Ink.muted)
                }
                if a.rescue && (!a.targetApp.isEmpty || !a.targetUrl.isEmpty) {
                    Button(a.targetApp.isEmpty ? "Open page" : "Jump to \(a.targetApp)") { s.jump(a) }.buttonStyle(Pill())
                }
                HStack(spacing: 8) {
                    Button(a.rescue ? "Done" : "Approve once") { send("approve") }.buttonStyle(Pill(primary: true))
                    Button(a.rescue ? "Dismiss" : "Deny") { send("deny") }.buttonStyle(Pill())
                    Button("Later") {
                        s.deferredApprovals.insert(a.id)
                        ApprovalHUD.shared.update(s.approvals)
                    }.buttonStyle(Pill())
                }
                if a.detail != nil {
                    HStack {
                        Field(prompt: "Steer this task…", text: $comment) { send("comment") }
                        Button("Send") { send("comment") }.buttonStyle(Pill()).disabled(comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
        }.disabled(sending)
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.strong))
    }
}

struct ApprovalStack: View {
    let items: [ApprovalItem]
    var body: some View {
        VStack(alignment: .trailing, spacing: 8) {
            ForEach(items.prefix(1)) { ApprovalCard(a: $0, s: IdeStore.shared) }
            if items.count > 1 { Button("\(items.count - 1) more in Hive") { NSApp.activate(); IdeStore.shared.openHive() }.buttonStyle(Pill()) }
        }
        .frame(width: 380).fixedSize(horizontal: false, vertical: true)
        .font(inter(13)).foregroundStyle(Ink.text).environment(\.colorScheme, .dark)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { ApprovalHUD.shared.resize($0) }
    }
}

final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }   // one click acts, even while another app is in front
}

// Top-right, above every app and without taking focus, whenever something is waiting on you.
@MainActor
final class ApprovalHUD {
    static let shared = ApprovalHUD()
    private var panel: NSPanel?
    private var host: FirstClickHostingView<ApprovalStack>?

    func update(_ pending: [ApprovalItem]) {
        let items = pending.filter { !IdeStore.shared.deferredApprovals.contains($0.id) }
        guard !items.isEmpty else { panel?.orderOut(nil); return }
        if let host { host.rootView = ApprovalStack(items: items) } else {
            let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 380, height: 160), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            p.isOpaque = false; p.backgroundColor = .clear; p.hasShadow = true; p.hidesOnDeactivate = false
            let h = FirstClickHostingView(rootView: ApprovalStack(items: items))
            p.contentView = h; panel = p; host = h
        }
        guard let panel, let host else { return }
        resize(host.fittingSize)
        panel.orderFrontRegardless()
    }
    func resize(_ size: CGSize) {
        guard let panel else { return }
        if let f = NSScreen.main?.visibleFrame { panel.setFrame(NSRect(x: f.maxX - size.width - 16, y: f.maxY - size.height - 16, width: size.width, height: size.height), display: true) }
    }
}

// MARK: - Parakeet dictation

struct VoiceSettings {
    enum Route { case local, vm }
    let runOn: String
    let autoPaste, copyClipboard: Bool
    let vmInstalled: Bool?

    init(_ status: [String: Any] = [:]) {
        let settings = status["settings"] as? [String: Any] ?? status
        runOn = settings["run_on"] as? String ?? "auto"
        autoPaste = settings["auto_paste"] as? Bool ?? true
        copyClipboard = settings["copy_clipboard"] as? Bool ?? true
        vmInstalled = status["vm_installed"] as? Bool
    }

    func route(local: Bool, server: Bool) -> Route? {
        if runOn != "vm", local { return .local }
        if runOn != "local", server, vmInstalled != false { return .vm }
        return nil
    }
}

extension IdeStore {
    func loadVoiceSettings() async -> VoiceSettings {
        // A failed status probe shouldn't overwrite chat errors or prevent offline dictation.
        if var req = request("GET", "/api/voice/status", timeout: 3) {
            req.cachePolicy = .reloadIgnoringLocalCacheData
            guard let (data, response) = try? await URLSession.shared.data(for: req), !Task.isCancelled,
                  (response as? HTTPURLResponse)?.statusCode == 200,
                  let status = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return voiceSettings }
            voiceSettings = VoiceSettings(status)
        }
        return voiceSettings
    }

    func transcribeVoice(_ wav: URL) async -> String? {
        guard var req = request("POST", "/api/voice/transcribe", timeout: 120) else { return nil }
        req.setValue("audio/wav", forHTTPHeaderField: "Content-Type")
        guard let (data, response) = try? await URLSession.shared.upload(for: req, fromFile: wav),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let result = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return result["text"] as? String
    }
}

/// Persistent in-memory NVIDIA Parakeet worker so the ~640 MB ONNX model loads once at Hive startup
/// and stays resident in RAM (~100-200ms per dictation instead of 3-4s cold reload every time).
private final class WarmParakeetWorker: @unchecked Sendable {
    private let queue = DispatchQueue(label: "hive.voice.warm", qos: .userInitiated)
    private let sttCmd = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let parakeetPy = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/.venv/bin/python3"
    private let parakeetDir = NSHomeDirectory() + "/.config/hive/addons/parakeet-voice/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"
    private var proc: Process?
    private var stdinHandle: FileHandle?
    private var stdoutHandle: FileHandle?
    private var buffer = Data()
    private var ready = false

    private static let serveScript = """
    import array, json, sys, wave, sherpa_onnx
    d = sys.argv[1]
    r = sherpa_onnx.OfflineRecognizer.from_transducer(
        encoder=f"{d}/encoder.int8.onnx", decoder=f"{d}/decoder.int8.onnx",
        joiner=f"{d}/joiner.int8.onnx", tokens=f"{d}/tokens.txt",
        num_threads=4, provider="cpu", decoding_method="greedy_search", model_type="nemo_transducer"
    )
    print("READY", flush=True)
    for line in sys.stdin:
        wav = line.strip()
        if not wav:
            continue
        try:
            with wave.open(wav, "rb") as w:
                sr, ch, raw = w.getframerate(), w.getnchannels(), w.readframes(w.getnframes())
            pcm = array.array("h", raw)
            s = r.create_stream()
            s.accept_waveform(sr, [pcm[i] / 32768.0 for i in range(0, len(pcm), ch)])
            r.decode_stream(s)
            print(json.dumps({"text": s.result.text.strip()}), flush=True)
        except Exception as e:
            print(json.dumps({"error": str(e)}), flush=True)
    """

    func warmup() {
        queue.async { [weak self] in
            self?.ensureReadyLocked()
        }
    }

    func shutdown() {
        queue.async { [weak self] in
            self?.resetLocked()
        }
    }

    func transcribe(_ wavPath: String) async -> String? {
        await withCheckedContinuation { cont in
            queue.async { [weak self] in
                guard let self else { cont.resume(returning: nil); return }
                guard self.ensureReadyLocked(), let input = self.stdinHandle else {
                    cont.resume(returning: nil)
                    return
                }
                guard let payload = (wavPath + "\n").data(using: .utf8) else {
                    cont.resume(returning: nil)
                    return
                }
                do {
                    try input.write(contentsOf: payload)
                } catch {
                    self.resetLocked()
                    cont.resume(returning: nil)
                    return
                }
                guard let line = self.readLineLocked(),
                      let data = line.data(using: .utf8),
                      let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                      let text = obj["text"] as? String else {
                    self.resetLocked()
                    cont.resume(returning: nil)
                    return
                }
                cont.resume(returning: text)
            }
        }
    }

    private func resetLocked() {
        try? stdinHandle?.close()
        try? stdoutHandle?.close()
        if let p = proc, p.isRunning { p.terminate() }
        proc = nil
        stdinHandle = nil
        stdoutHandle = nil
        buffer.removeAll()
        ready = false
    }

    private func readLineLocked() -> String? {
        guard let out = stdoutHandle else { return nil }
        while true {
            if let nl = buffer.firstIndex(of: 0x0a) {
                let lineData = buffer.subdata(in: buffer.startIndex..<nl)
                buffer.removeSubrange(buffer.startIndex...nl)
                return String(data: lineData, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let chunk = out.availableData
            if chunk.isEmpty { return nil }
            buffer.append(chunk)
        }
    }

    @discardableResult
    private func ensureReadyLocked() -> Bool {
        if ready, let p = proc, p.isRunning { return true }
        resetLocked()
        let fm = FileManager.default
        let p = Process()
        if fm.isExecutableFile(atPath: parakeetPy), fm.fileExists(atPath: parakeetDir + "/encoder.int8.onnx") {
            p.executableURL = URL(fileURLWithPath: parakeetPy)
            p.arguments = ["-u", "-c", Self.serveScript, parakeetDir]
        } else if fm.isExecutableFile(atPath: sttCmd),
                  let body = try? String(contentsOfFile: sttCmd, encoding: .utf8),
                  body.contains("--serve") {
            p.executableURL = URL(fileURLWithPath: sttCmd)
            p.arguments = ["--serve"]
        } else {
            return false
        }
        let inPipe = Pipe(), outPipe = Pipe(), errPipe = Pipe()
        p.standardInput = inPipe
        p.standardOutput = outPipe
        p.standardError = errPipe
        p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
        do {
            try p.run()
        } catch {
            return false
        }
        proc = p
        stdinHandle = inPipe.fileHandleForWriting
        stdoutHandle = outPipe.fileHandleForReading
        buffer.removeAll()
        while let line = readLineLocked() {
            if line == "READY" {
                ready = true
                return true
            }
        }
        resetLocked()
        return false
    }
}

@MainActor
final class VoiceEngine: ObservableObject {
    static let shared = VoiceEngine()
    enum Target: String { case quickBar, composer, idea, superwhisper }
    enum Phase: Equatable {
        case starting, listening(Date), transcribing, installing, micDenied
        case notice(String), done(String), manual(String)
        var hidesClose: Bool {
            switch self {
            case .done, .starting, .transcribing: return true
            default: return false
            }
        }
    }

    @Published private(set) var target: Target?
    @Published private(set) var phase: Phase = .starting {
        didSet { if target == .superwhisper { pill?.updateLayout(for: phase) } }
    }
    private let stt = NSHomeDirectory() + "/.config/hive/stt-cmd"
    private let warm = WarmParakeetWorker()
    private var settings = VoiceSettings()
    private var route: VoiceSettings.Route = .local
    private var recorder: AVAudioRecorder?
    private var work: Task<Void, Never>?
    private var process: Process?
    private var pill: VoicePillPanel?
    private var installing = false
    var localReady: Bool { FileManager.default.isExecutableFile(atPath: stt) }

    private init() {}

    func warmup() {
        if localReady { warm.warmup() }
    }

    func shutdown() {
        cancel()
        warm.shutdown()
    }

    func toggle(_ destination: Target) {
        if target == destination {
            switch phase {
            case .listening:
                stopListeningAndTranscribe(destination)
                return
            case .starting, .transcribing, .installing: return
            default: break
            }
        }
        cancel()
        target = destination
        if destination == .superwhisper {
            if pill == nil { pill = VoicePillPanel() }
            pill?.show(for: .starting)
        }
        work = Task { await start() }
    }

    private func stopListeningAndTranscribe(_ destination: Target) {
        guard case .listening = phase else { return }
        recorder?.stop()
        phase = .transcribing
        work = Task { await transcribe(destination) }
    }

    func cancel() {
        work?.cancel()
        work = nil
        if let process, process.isRunning { process.terminate() }
        process = nil
        recorder?.stop()
        discardAudio()
        target = nil
        phase = .starting
        pill?.hide()
    }

    private func discardAudio() {
        if let recorder { try? FileManager.default.removeItem(at: recorder.url) }
        recorder = nil
    }

    private func start() async {
        guard !Task.isCancelled else { return }
        let store = IdeStore.shared
        // Fast path: start recording immediately using cached settings when local Parakeet is installed
        // instead of stalling up to 3 seconds waiting on a network /api/voice/status probe.
        var status = store.voiceSettings
        if localReady, status.runOn != "vm" {
            Task { _ = await store.loadVoiceSettings() }
            warm.warmup()
        } else {
            status = await store.loadVoiceSettings()
            guard !Task.isCancelled else { return }
        }
        settings = status
        guard let selected = status.route(local: localReady, server: store.node != nil) else {
            phase = installing ? .installing : .notice(status.runOn == "vm" ? "Server voice not set up" : "Voice model needed")
            return
        }
        route = selected
        let allowed: Bool
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: allowed = true
        case .notDetermined:
            NSApp.activate(ignoringOtherApps: true)
            allowed = await AVCaptureDevice.requestAccess(for: .audio)
        default: allowed = false
        }
        guard !Task.isCancelled else { return }
        guard allowed else { phase = .micDenied; return }
        let wav = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        let format = [AVFormatIDKey: Int(kAudioFormatLinearPCM), AVSampleRateKey: 16000,
                      AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16]
        guard let mic = try? AVAudioRecorder(url: wav, settings: format), mic.prepareToRecord(), mic.record() else {
            try? FileManager.default.removeItem(at: wav)
            phase = .notice("Couldn’t start mic")
            return
        }
        recorder = mic
        phase = .listening(Date())
    }

    private func transcribe(_ destination: Target) async {
        guard !Task.isCancelled, let wav = recorder?.url else { return }
        let output: String?
        switch route {
        case .local:
            if let fast = await warm.transcribe(wav.path) {
                output = fast
            } else {
                let command = Process()
                process = command
                let (ok, text) = await Task.detached { [stt, path = IdeStore.shared.loginPath] in
                    IdeStore.runSync(stt, [wav.path], cwd: NSHomeDirectory(), pathEnv: path, mergeStderr: false, process: command)
                }.value
                output = ok ? text : nil
                warm.warmup()
            }
        case .vm:
            output = await IdeStore.shared.transcribeVoice(wav)
        }
        guard !Task.isCancelled else { return }
        process = nil
        discardAudio()
        guard let words = output?.trimmingCharacters(in: .whitespacesAndNewlines) else {
            phase = .notice("Transcription failed")
            return
        }
        guard !words.isEmpty else { phase = .notice("No speech detected"); return }
        saveTranscript(words, target: destination)
        switch destination {
        case .composer: Self.append(words, to: &IdeStore.shared.input)
        case .idea: Self.append(words, to: &IdeStore.shared.idea)
        case .quickBar: Self.append(words, to: &QuickBar.shared.text)
        case .superwhisper: deliver(words); return
        }
        target = nil
    }

    private func saveTranscript(_ words: String, target: Target) {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let targetName = target.rawValue
        // Persist locally first (works 100% offline) so transcripts are never lost when clipboard is overwritten.
        Task.detached(priority: .utility) {
            let dir = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive")
            let file = dir.appendingPathComponent("transcripts.jsonl")
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let row: [String: Any] = ["at": nowMs, "target": targetName, "text": words]
            guard let json = try? JSONSerialization.data(withJSONObject: row), var line = String(data: json, encoding: .utf8) else { return }
            line.append("\n")
            let data = Data(line.utf8)
            if FileManager.default.fileExists(atPath: file.path), let handle = try? FileHandle(forWritingTo: file) {
                defer { try? handle.close() }
                _ = try? handle.seekToEnd()
                try? handle.write(contentsOf: data)
            } else {
                FileManager.default.createFile(atPath: file.path, contents: data, attributes: [.posixPermissions: 0o600])
            }
        }
        // Also mirror to Hive Data (objects kind="transcript") when connected so transcripts are searchable across devices.
        let firstLine = words.split(whereSeparator: \.isNewline).first.map(String.init) ?? words
        let title = String(firstLine.prefix(80))
        Task {
            let saved = await IdeStore.shared.api("POST", "/api/objects", body: [
                "kind": "transcript",
                "status": "saved",
                "title": title,
                "data": ["text": words, "target": targetName, "at": nowMs],
            ])
            if saved != nil { IdeStore.shared.refreshState() }
        }
    }

    static func append(_ words: String, to text: inout String) {
        text += (text.last?.isWhitespace == false ? " " : "") + words
    }

    func openSettings() {
        guard IdeStore.shared.node != nil else { phase = .notice("Connect Hive Server"); return }
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        IdeStore.shared.openApp("parakeet-voice")
    }

    func openMicSettings() {
        if target == .quickBar { QuickBar.shared.hide() } else { cancel() }
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone") {
            NSWorkspace.shared.open(url)
        }
    }

    func installLocal() {
        guard !installing else { return }
        installing = true
        phase = .installing
        Task {
            let ok = await Task.detached { [path = IdeStore.shared.loginPath] in
                let bins = [IdeStore.hiveBin, "/Applications/Hive.app/Contents/MacOS/hive"]
                let hive = bins.first(where: FileManager.default.isExecutableFile(atPath:)) ?? "hive"
                return IdeStore.runSync("/usr/bin/env", [hive, "addon", "install", "parakeet-voice"], cwd: NSHomeDirectory(), pathEnv: path).0
            }.value
            installing = false
            if ok && localReady { warm.warmup() }
            guard phase == .installing, target != nil else { return }
            phase = .notice(ok && localReady ? (settings.runOn == "vm" ? "Ready · select Local" : "Parakeet ready & warming in RAM") : "Install failed")
        }
    }

    private static func canPasteIntoFrontApp() -> Bool {
        let sys = AXUIElementCreateSystemWide()
        var raw: CFTypeRef?
        if AXUIElementCopyAttributeValue(sys, kAXFocusedUIElementAttribute as CFString, &raw) == .success,
           let raw, CFGetTypeID(raw) == AXUIElementGetTypeID() {
            let el = raw as! AXUIElement
            var roleRef: CFTypeRef?
            let role = (AXUIElementCopyAttributeValue(el, kAXRoleAttribute as CFString, &roleRef) == .success ? roleRef as? String : nil) ?? ""
            if ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"].contains(role) { return true }
            var settable: DarwinBoolean = false
            if AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &settable) == .success && settable.boolValue { return true }
            var editableRef: CFTypeRef?
            if AXUIElementCopyAttributeValue(el, "AXEditableAncestor" as CFString, &editableRef) == .success && editableRef != nil { return true }
        }
        // Electron/Chromium/WebView apps (Antigravity, VS Code, Chrome) return -25204/-25212 for AX focused element,
        // so fall back to the frontmost app's Edit -> Paste (⌘V) menu state (enabled when pasteable, disabled on Finder/read-only pages).
        guard let pid = NSWorkspace.shared.frontmostApplication?.processIdentifier else { return true }
        let appEl = AXUIElementCreateApplication(pid)
        var mb: CFTypeRef?
        guard AXUIElementCopyAttributeValue(appEl, kAXMenuBarAttribute as CFString, &mb) == .success,
              let mb, CFGetTypeID(mb) == AXUIElementGetTypeID() else { return true }
        var menus: CFTypeRef?
        guard AXUIElementCopyAttributeValue(mb as! AXUIElement, kAXChildrenAttribute as CFString, &menus) == .success,
              let bar = menus as? [AXUIElement] else { return true }
        for m in bar {
            var sub: CFTypeRef?
            guard AXUIElementCopyAttributeValue(m, kAXChildrenAttribute as CFString, &sub) == .success,
                  let menu = (sub as? [AXUIElement])?.first else { continue }
            var items: CFTypeRef?
            guard AXUIElementCopyAttributeValue(menu, kAXChildrenAttribute as CFString, &items) == .success,
                  let arr = items as? [AXUIElement] else { continue }
            for it in arr {
                var cmd: CFTypeRef?
                guard AXUIElementCopyAttributeValue(it, kAXMenuItemCmdCharAttribute as CFString, &cmd) == .success,
                      (cmd as? String)?.uppercased() == "V" else { continue }
                var mods: CFTypeRef?
                _ = AXUIElementCopyAttributeValue(it, kAXMenuItemCmdModifiersAttribute as CFString, &mods)
                if ((mods as? Int) ?? 0) != 0 { continue }
                var en: CFTypeRef?
                if AXUIElementCopyAttributeValue(it, kAXEnabledAttribute as CFString, &en) == .success, let ok = en as? Bool {
                    return ok
                }
            }
        }
        return true
    }

    private func deliver(_ words: String) {
        guard settings.autoPaste, AXIsProcessTrusted() else {
            copyManually(words)
            return
        }
        let board = NSPasteboard.general
        let saved: [NSPasteboardItem] = settings.copyClipboard ? [] : (board.pasteboardItems ?? []).map { item in
            let snap = NSPasteboardItem()
            for type in item.types { if let data = item.data(forType: type) { snap.setData(data, forType: type) } }
            return snap
        }
        // Populate pasteboard first so macOS enables Edit -> Paste even if the clipboard started empty.
        guard copy(words, temporary: false) else { return }
        guard Self.canPasteIntoFrontApp() else {
            finish("Copied to clipboard")
            return
        }
        if !settings.copyClipboard {
            let count = board.changeCount
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) {
                guard board.changeCount == count else { return }
                board.clearContents()
                if !saved.isEmpty { board.writeObjects(saved) }
            }
        }
        let label = settings.copyClipboard ? "Pasted · Copied to clipboard" : "Pasted"
        finish(label)
        // Brief 45ms pasteboard settle so Chromium/Electron/Antigravity textboxes always read the new clipboard before ⌘V.
        Task {
            try? await Task.sleep(for: .milliseconds(45))
            if let down = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: true),
               let up = CGEvent(keyboardEventSource: nil, virtualKey: 9, keyDown: false) {
                down.flags = .maskCommand
                up.flags = .maskCommand
                down.post(tap: .cghidEventTap)
                try? await Task.sleep(for: .milliseconds(15))
                up.post(tap: .cghidEventTap)
            }
        }
    }

    func copyManually(_ words: String) {
        if copy(words, temporary: false) {
            finish("Copied to clipboard")
        }
    }

    private func copy(_ words: String, temporary: Bool) -> Bool {
        let board = NSPasteboard.general
        // Auto-paste needs a temporary clipboard even when keeping a copy is off.
        let saved: [NSPasteboardItem] = temporary ? (board.pasteboardItems ?? []).map { item in
            let snapshot = NSPasteboardItem()
            for type in item.types {
                if let data = item.data(forType: type) { snapshot.setData(data, forType: type) }
            }
            return snapshot
        } : []
        board.clearContents()
        let ok = board.setString(words, forType: .string)
        if temporary {
            let count = board.changeCount
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) {
                guard board.changeCount == count else { return }
                board.clearContents()
                if !saved.isEmpty { board.writeObjects(saved) }
            }
        }
        if !ok { phase = .manual(words) }
        return ok
    }

    private func finish(_ label: String) {
        phase = .done(label)
        work = Task {
            try? await Task.sleep(for: .seconds(2.0))
            if !Task.isCancelled { cancel() }
        }
    }
}

private struct VoiceMic: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared

    var body: some View {
        let active = voice.target == target
        if active && (voice.phase == .transcribing || voice.phase == .starting) {
            Spinner().frame(width: 30)
        } else {
            let listening = active && isListening
            IconButton(icon: listening ? "stop.circle.fill" : "mic", help: listening ? "Stop dictation" : "Dictate", on: listening) {
                voice.toggle(target)
            }.disabled(active && voice.phase == .installing)
        }
    }

    private var isListening: Bool {
        if case .listening = voice.phase { return true }
        return false
    }
}

private struct VoiceStatus: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared
    private var pill: Bool { target == .superwhisper }

    var body: some View {
        if voice.target == target {
            HStack(spacing: 9) {
                switch voice.phase {
                case .starting:
                    Spinner()
                    Text("Starting mic…")
                case .listening(let start):
                    Image(systemName: "circle.fill").foregroundStyle(.red).font(.system(size: 9))
                        .symbolEffect(.pulse, options: .repeating)
                    TimelineView(.periodic(from: start, by: 1)) { tick in
                        let seconds = max(0, Int(tick.date.timeIntervalSince(start)))
                        Text(String(format: "%d:%02d", seconds / 60, seconds % 60)).monospacedDigit()
                    }
                    Text(pill ? "Listening · fn to finish" : "Listening")
                case .transcribing:
                    Spinner()
                    Text("Transcribing…")
                case .installing:
                    Spinner()
                    Text("Downloading voice model (~640 MB)…")
                case .micDenied:
                    Text(pill ? "Allow mic in Settings" : "Allow mic in System Settings").foregroundStyle(Ink.muted)
                    Button(pill ? "Open Settings" : "Open Mic Settings") { voice.openMicSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .notice(let note):
                    Text(note).foregroundStyle(Ink.muted)
                    if !voice.localReady {
                        Button(pill ? "Download" : "Download (~640 MB)") { voice.installLocal() }
                            .help("Download local voice model (~640 MB)").foregroundStyle(Ink.honey).fixedSize()
                    }
                    Button(pill ? "Settings" : "Voice Settings") { voice.openSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .done(let label):
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Ink.good)
                    Text(label).fixedSize()
                case .manual(let words):
                    Text("Saved · Couldn’t copy").foregroundStyle(Ink.muted)
                    Button("Copy") { voice.copyManually(words) }.foregroundStyle(Ink.honey).fixedSize()
                }
                if !pill || !voice.phase.hidesClose {
                    Button { voice.cancel() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.muted)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.help(voice.phase == .installing ? "Hide" : "Cancel")
                }
            }
            .buttonStyle(HandPlain()).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
            .padding(.horizontal, pill ? 16 : 16).padding(.bottom, target == .quickBar ? 12 : 0)
            .onAppear { if target == .quickBar { QuickBar.shared.resize() } }
            .onDisappear { if target == .quickBar { QuickBar.shared.resize() } }
        }
    }
}

private final class VoicePillPanel: QuickBarPanel {
    override var canBecomeKey: Bool { false }
    private var draggedCenter: NSPoint?
    private var dragDownScreen: NSPoint?
    private var dragStartOrigin: NSPoint?
    private var didDrag = false

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 260, height: 44),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isFloatingPanel = true
        becomesKeyOnlyIfNeeded = true
        hidesOnDeactivate = false
        isMovable = true
        isMovableByWindowBackground = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        contentView = FirstClickHostingView(rootView: VoiceStatus(target: .superwhisper)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.card, in: Capsule())
            .overlay(Capsule().strokeBorder(Ink.strong))
            .preferredColorScheme(.dark))
    }

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown:
            dragDownScreen = NSEvent.mouseLocation
            dragStartOrigin = frame.origin
            didDrag = false
            super.sendEvent(event)
        case .leftMouseDragged:
            if let down = dragDownScreen, let origin = dragStartOrigin {
                let cur = NSEvent.mouseLocation
                let dx = cur.x - down.x
                let dy = cur.y - down.y
                if didDrag || hypot(dx, dy) >= 3 {
                    didDrag = true
                    setFrameOrigin(NSPoint(x: origin.x + dx, y: origin.y + dy))
                    draggedCenter = NSPoint(x: frame.midX, y: frame.midY)
                    return
                }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let wasDrag = didDrag
            dragDownScreen = nil
            dragStartOrigin = nil
            didDrag = false
            if wasDrag {
                if let cancel = NSEvent.mouseEvent(
                    with: .leftMouseUp,
                    location: NSPoint(x: -1000, y: -1000),
                    modifierFlags: event.modifierFlags,
                    timestamp: event.timestamp,
                    windowNumber: windowNumber,
                    context: nil,
                    eventNumber: event.eventNumber,
                    clickCount: 1,
                    pressure: 0
                ) {
                    super.sendEvent(cancel)
                }
                return
            }
            super.sendEvent(event)
        default:
            super.sendEvent(event)
        }
    }

    private func targetSize(for phase: VoiceEngine.Phase, bounds: NSRect) -> NSSize {
        switch phase {
        case .starting, .transcribing:
            return NSSize(width: min(195, bounds.width - 32), height: 44)
        case .listening:
            return NSSize(width: min(286, bounds.width - 32), height: 44)
        case .done(let label):
            return NSSize(width: min(label.count > 20 ? 280 : 215, bounds.width - 32), height: 44)
        default:
            return NSSize(width: min(370, bounds.width - 32), height: 46)
        }
    }

    func show(for phase: VoiceEngine.Phase) {
        draggedCenter = nil
        updateLayout(for: phase)
        orderFrontRegardless()
    }

    func updateLayout(for phase: VoiceEngine.Phase) {
        let screen = NSScreen.screens.first { $0.frame.contains(draggedCenter ?? NSEvent.mouseLocation) } ?? NSScreen.main
        guard let bounds = screen?.visibleFrame else { return }
        let size = targetSize(for: phase, bounds: bounds)
        let center = draggedCenter ?? NSPoint(x: bounds.midX, y: bounds.midY)
        let minX = bounds.minX + 16
        let maxX = max(minX, bounds.maxX - size.width - 16)
        let minY = bounds.minY + 24
        let maxY = max(minY, bounds.maxY - size.height - 24)
        let origin = NSPoint(
            x: min(maxX, max(minX, center.x - size.width / 2)),
            y: min(maxY, max(minY, center.y - size.height / 2))
        )
        setFrame(NSRect(origin: origin, size: size), display: true, animate: isVisible)
    }

    func hide() {
        draggedCenter = nil
        orderOut(nil)
    }
}

// MARK: - Floating Quick Bar (`fn+Shift` chord; `fn` tap dictates anywhere)

class QuickBarPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func noResponder(for eventSelector: Selector) {} // never trigger macOS alert beeps on floating panels
}

struct QuickTask: Identifiable { let id: Int; let title, status: String }

extension IdeStore {
    func ask(_ text: String, context: [String: Any]) async -> (reply: String, tasks: [QuickTask]) {
        let ctx = context.merging(["provider": provider, "effort": effort, "model": model, "mode": mode]) { a, _ in a }
        let body: [String: Any] = ["text": text, "node": "mac", "context": ctx]
        defer { refreshState(); refreshChat() }
        guard let r = await api("POST", "/api/requests?wait=1", body: body, timeout: 430) as? [String: Any] else {
            return (statusNote.isEmpty ? "Can’t reach Hive." : statusNote, [])
        }
        let reply = (r["reply"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let tasks = (r["tasks"] as? [[String: Any]] ?? []).map {
            QuickTask(id: $0["id"] as? Int ?? 0, title: $0["title"] as? String ?? "", status: $0["status"] as? String ?? "")
        }
        return (reply.isEmpty && tasks.isEmpty ? "Sent to Hive." : reply, tasks)
    }
}

struct QuickTextField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let onBind: (NSTextField) -> Void
    let onSubmit: () -> Void
    let onEscape: () -> Void

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: QuickTextField
        init(_ p: QuickTextField) { parent = p }
        func controlTextDidChange(_ n: Notification) {
            if let f = n.object as? NSTextField { parent.text = f.stringValue }
        }
        func controlTextDidBeginEditing(_ n: Notification) {
            if let tv = n.userInfo?["NSFieldEditor"] as? NSTextView {
                tv.insertionPointColor = NSColor(srgbRed: 0.941, green: 0.706, blue: 0.227, alpha: 1)
            }
        }
        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            if sel == #selector(NSResponder.insertNewline(_:)) { parent.onSubmit(); return true }
            if sel == #selector(NSResponder.cancelOperation(_:)) { parent.onEscape(); return true }
            return false
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSTextField {
        let f = NSTextField()
        f.isBordered = false; f.drawsBackground = false; f.focusRingType = .none
        f.font = NSFont(name: "Inter", size: 16) ?? .systemFont(ofSize: 16)
        f.textColor = NSColor(srgbRed: 0.965, green: 0.945, blue: 0.902, alpha: 1)
        f.usesSingleLineMode = true; f.lineBreakMode = .byTruncatingHead; f.cell?.isScrollable = true
        f.placeholderAttributedString = NSAttributedString(
            string: placeholder,
            attributes: [.foregroundColor: NSColor(srgbRed: 0.541, green: 0.510, blue: 0.467, alpha: 1),
                         .font: f.font ?? .systemFont(ofSize: 16)]
        )
        f.delegate = context.coordinator
        onBind(f)
        return f
    }
    func updateNSView(_ f: NSTextField, context: Context) {
        context.coordinator.parent = self
        if f.placeholderString != placeholder { f.placeholderString = placeholder }
        if f.stringValue != text { f.stringValue = text }
        onBind(f)
    }
}

@MainActor
final class QuickBar: ObservableObject {
    static let shared = QuickBar()
    @Published var text = ""
    @Published var prompt = ""
    @Published var reply = ""
    @Published var tasks: [QuickTask] = []
    @Published var sending = false
    @Published var frontApp = ""
    @Published var screenshot: Data? = nil
    @Published var screenshotThumb: NSImage? = nil
    @Published var capturing = false

    weak var textField: NSTextField?
    private var panel: QuickBarPanel?
    private var host: NSHostingView<QuickBarView>?
    private var fnDown: Date?
    private var fnShiftChord = false
    private var globalMon: Any?
    private var localMon: Any?
    private var eventTap: CFMachPort?
    private var eventTapSource: CFRunLoopSource?
    private var axTimer: Timer?

    func start() {
        guard localMon == nil else { return }
        let mask: NSEvent.EventTypeMask = [.flagsChanged, .keyDown]
        localMon = NSEvent.addLocalMonitorForEvents(matching: mask) { [weak self] e in
            let (t, k, m) = (e.type, e.keyCode, e.modifierFlags)
            let swallow = MainActor.assumeIsolated {
                guard let self else { return false }
                if t == .flagsChanged, let tap = self.eventTap, CGEvent.tapIsEnabled(tap: tap) { return false }
                return self.handle(type: t, keyCode: k, flags: m, local: true)
            }
            return swallow ? nil : e
        }
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        if AXIsProcessTrustedWithOptions(opts) {
            attachGlobal()
        } else {
            axTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] t in
                guard AXIsProcessTrusted() else { return }
                t.invalidate()
                guard let me = self else { return }
                Task { @MainActor in me.attachGlobal() }
            }
        }
    }

    private func attachGlobal() {
        guard eventTap == nil, globalMon == nil else { return }
        let mask: CGEventMask = (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.keyDown.rawValue)
        if let tap = CGEvent.tapCreate(
            tap: .cgSessionEventTap,
            place: .headInsertEventTap,
            options: .defaultTap,
            eventsOfInterest: mask,
            callback: { _, type, event, _ in
                MainActor.assumeIsolated {
                    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                        if let t = QuickBar.shared.eventTap { CGEvent.tapEnable(tap: t, enable: true) }
                        return Unmanaged.passUnretained(event)
                    }
                    guard type == .flagsChanged || type == .keyDown else { return Unmanaged.passUnretained(event) }
                    let evType: NSEvent.EventType = type == .flagsChanged ? .flagsChanged : .keyDown
                    let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                    let flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
                    // Swallow bare fn tap release so macOS (AppleFnUsageType = 3) never plays the Dictation chime.
                    if QuickBar.shared.handle(type: evType, keyCode: keyCode, flags: flags, local: false) { return nil }
                    return Unmanaged.passUnretained(event)
                }
            },
            userInfo: nil
        ) {
            let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .commonModes)
            CGEvent.tapEnable(tap: tap, enable: true)
            eventTap = tap
            eventTapSource = source
            return
        }
        globalMon = NSEvent.addGlobalMonitorForEvents(matching: [.flagsChanged, .keyDown]) { [weak self] e in
            let (t, k, m) = (e.type, e.keyCode, e.modifierFlags)
            guard let me = self else { return }
            Task { @MainActor in _ = me.handle(type: t, keyCode: k, flags: m, local: false) }
        }
    }

    private func handle(type: NSEvent.EventType, keyCode: UInt16, flags: NSEvent.ModifierFlags, local: Bool) -> Bool {
        let fn = keyCode == 63 || keyCode == 179
        let shift = keyCode == 56 || keyCode == 60
        if type == .flagsChanged, fn || shift, flags.intersection([.command, .option, .control]).isEmpty {
            if flags.contains([.function, .shift]) {
                fnShiftChord = true
                fnDown = nil
            } else if fnShiftChord {
                // Fire on the first release, in either order. Always pass modifier events through.
                fnShiftChord = false
                toggle()
            } else if fn && flags.contains(.function) {
                fnDown = Date()
            } else {
                if fn, let start = fnDown, Date().timeIntervalSince(start) < 0.6 {
                    VoiceEngine.shared.toggle(.superwhisper)
                    fnDown = nil
                    return true
                }
                fnDown = nil
            }
            return false
        }
        fnDown = nil
        fnShiftChord = false
        if local && type == .keyDown && keyCode == 53 && panel?.isVisible == true && panel?.isKeyWindow == true {
            hide(); return true
        }
        return false
    }

    private func ensurePanel() -> QuickBarPanel {
        if let p = panel { return p }
        let p = QuickBarPanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 64), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.isFloatingPanel = true; p.hidesOnDeactivate = false; p.isOpaque = false
        p.backgroundColor = .clear; p.hasShadow = true; p.isMovableByWindowBackground = true
        let hv = NSHostingView(rootView: QuickBarView(b: self))
        p.contentView = hv
        panel = p; host = hv
        return p
    }

    func resize() {
        DispatchQueue.main.async { [weak self] in
            guard let self, let p = self.panel, let hv = self.host else { return }
            hv.layoutSubtreeIfNeeded()
            let top = p.frame.maxY, x = p.frame.origin.x
            let h = min(max(hv.fittingSize.height, 64), 420)
            p.setFrame(NSRect(x: x, y: top - h, width: 600, height: h), display: true)
        }
    }

    func toggle() {
        if panel?.isVisible == true { hide(); return }
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel()
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        let vf = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        let h = min(max(host?.fittingSize.height ?? 64, 64), 420)
        p.setFrame(NSRect(x: vf.midX - 300, y: vf.origin.y + vf.height * 0.72 - h, width: 600, height: h), display: true)
        p.makeKeyAndOrderFront(nil)
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in
            if let self, let f = self.textField { self.panel?.makeFirstResponder(f) }
        }
    }

    func hide() {
        if VoiceEngine.shared.target == .quickBar { VoiceEngine.shared.cancel() }
        panel?.orderOut(nil)
    }

    func clearScreenshot() {
        screenshot = nil
        screenshotThumb = nil
        resize()
    }

    func captureScreen() {
        guard !capturing else { return }
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess()
            reply = "Allow Screen Recording for Hive in System Settings, then click Screenshot again."
            resize()
            return
        }
        capturing = true
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        panel?.orderOut(nil)
        Task {
            defer {
                capturing = false
                panel?.makeKeyAndOrderFront(nil)
                if let f = textField { panel?.makeFirstResponder(f) }
                resize()
            }
            try? await Task.sleep(for: .milliseconds(70))
            guard let id = screen?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID,
                  let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true),
                  let display = content.displays.first(where: { $0.displayID == id }) else {
                reply = "Couldn’t capture screen."
                return
            }
            let filter = SCContentFilter(display: display, excludingWindows: [])
            let config = SCStreamConfiguration()
            let scale = screen?.backingScaleFactor ?? 2
            config.width = Int(ceil(display.frame.width * scale))
            config.height = Int(ceil(display.frame.height * scale))
            config.showsCursor = false
            guard let cg = try? await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config),
                  let png = NSBitmapImageRep(cgImage: cg).representation(using: .png, properties: [:]) else {
                reply = "Couldn’t capture screen."
                return
            }
            screenshot = png
            screenshotThumb = NSImage(data: png)
        }
    }

    func send() {
        let q = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (!q.isEmpty || screenshot != nil), !sending else { return }
        let png = screenshot
        let label = q.isEmpty ? "Screenshot" : q
        text = ""; screenshot = nil; screenshotThumb = nil; prompt = label; reply = ""; tasks = []; sending = true; resize()
        Task {
            var body = q.isEmpty ? "Look at this screenshot." : q
            var ctx: [String: Any] = ["app": frontApp]
            if let png {
                let uploaded = await IdeStore.shared.api("POST", "/api/files?node=mac&name=screenshot.png", body: ["data": png.base64EncodedString()], timeout: 120) as? [String: Any]
                guard let path = uploaded?["path"] as? String, !path.isEmpty else {
                    reply = "Screenshot upload failed. Try again."
                    screenshot = png; screenshotThumb = NSImage(data: png)
                    if text.isEmpty { text = q }
                    sending = false; resize()
                    return
                }
                body += "\n\nAttachment: \(path)"
                ctx["screenshot"] = path
            }
            (reply, tasks) = await IdeStore.shared.ask(body, context: ctx)
            sending = false; resize()
        }
    }

    // Save Note: the thought goes straight into Idea Space (no agent) and the bar gets out of the way at once.
    func saveNote() {
        let q = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return }
        text = ""; hide()
        Task { if !(await IdeStore.shared.saveNote(q)) { text = q } }
    }

    func openTask(_ id: Int) {
        hide(); IdeStore.shared.open(task: id)
        NSApp.activate(ignoringOtherApps: true)
        NSApp.windows.first { !($0 is QuickBarPanel) && $0.canBecomeMain }?.makeKeyAndOrderFront(nil)
    }
}

struct QuickBarView: View {
    @ObservedObject var b: QuickBar

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Logo(size: 24)
                QuickTextField(text: $b.text, placeholder: "Ask Hive, or jot a note…", onBind: { b.textField = $0 }, onSubmit: { b.send() }, onEscape: { b.hide() })
                    .frame(height: 24)
                IconButton(icon: "camera", help: "Take Screenshot", on: b.screenshot != nil) { b.captureScreen() }
                VoiceMic(target: .quickBar)
                if b.sending {
                    Spinner().padding(.horizontal, 6)
                } else {
                    let blank = b.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    let canSend = !blank || b.screenshot != nil
                    Button { b.saveNote() } label: {
                        Text("Save Note").font(inter(12.5, .semibold)).foregroundStyle(blank ? Ink.faint : Ink.text)
                            .padding(.horizontal, 11).frame(height: 28).background(Ink.hover, in: Capsule()).contentShape(Capsule())
                    }.buttonStyle(HandPlain()).disabled(blank).keyboardShortcut(.return, modifiers: .command).help("Save to Idea Space without asking an agent (⌘↩)")
                    Button { b.send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 12, weight: .bold)).foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .frame(width: 28, height: 28).background(canSend ? Ink.honey : Ink.on, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(!canSend).help("Send to Hive (↩)")
                }
                Button { b.hide() } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            }.padding(.horizontal, 16).padding(.vertical, 16)

            if let thumb = b.screenshotThumb {
                HStack(spacing: 8) {
                    Image(nsImage: thumb).resizable().aspectRatio(contentMode: .fill)
                        .frame(width: 44, height: 28).clipShape(RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                    Text("Full-screen screenshot attached").font(inter(12, .medium)).foregroundStyle(Ink.muted)
                    Spacer()
                    Button { b.clearScreenshot() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.faint)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).help("Remove screenshot")
                }
                .padding(.horizontal, 10).padding(.vertical, 6)
                .background(Ink.hover, in: RoundedRectangle(cornerRadius: 10))
                .padding(.horizontal, 16).padding(.bottom, 12)
            }
            VoiceStatus(target: .quickBar)
            if b.sending || !b.reply.isEmpty || !b.tasks.isEmpty {
                Hair()
                ViewThatFits(in: .vertical) {
                    answerBody.fixedSize(horizontal: false, vertical: true)
                    ScrollView { answerBody }.frame(height: 300).scrollIndicators(.never)
                }
            }
        }
        .frame(width: 600)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Ink.strong))
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark)
        .onChange(of: b.reply) { _, _ in b.resize() }
        .onChange(of: b.tasks.count) { _, _ in b.resize() }
        .onChange(of: b.sending) { _, _ in b.resize() }
    }

    private var answerBody: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !b.prompt.isEmpty {
                Text("“\(b.prompt)”").font(inter(12.5)).foregroundStyle(Ink.faint).lineLimit(2)
            }
            if b.sending {
                HStack(spacing: 8) { Spinner(); Text("Thinking…").font(inter(13.5)).foregroundStyle(Ink.muted) }
            } else {
                if !b.reply.isEmpty {
                    Text(Prose.inline(b.reply)).font(inter(14)).lineSpacing(3).textSelection(.enabled).tint(Ink.link)
                }
                if !b.tasks.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(b.tasks) { t in
                            Button { b.openTask(t.id) } label: {
                                HStack(spacing: 8) {
                                    Text("#\(t.id)").font(mono(11.5)).foregroundStyle(Ink.honey)
                                    Text(t.title).font(inter(13, .medium)).lineLimit(1)
                                    Spacer()
                                    Tag(text: t.status)
                                }.padding(.horizontal, 10).padding(.vertical, 7).background(Ink.hover, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                            }.buttonStyle(HandPlain())
                        }
                    }
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
    }
}

// Nonactivating floating bar showing live work/thinking dialogue and a Take Back button + ⌃⌥⎋ hotkey.
@MainActor
final class MacControlIndicator {
    static let shared = MacControlIndicator()
    nonisolated static let revokePath = NSHomeDirectory() + "/.hive/control-revoke"
    private var observer: NSObjectProtocol?
    private var panel: NSPanel?
    private var expiry: Timer?
    private var dismissal: Timer?
    private var dialogueTimer: Timer?
    private var globalKeyMon: Any?
    private var localKeyMon: Any?
    private var isActive = false
    private var lastStatusText = "You can use your Mac again"

    nonisolated static func isTakeBackShortcut(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Bool {
        keyCode == 53 && flags.intersection([.control, .option, .command, .shift]) == [.control, .option]
    }

    nonisolated static func writeRevokeMarker(at path: String = revokePath, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? "\(nowMs)\n".write(to: url, atomically: true, encoding: .utf8)
    }

    func start() {
        observer = DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.control"), object: nil, queue: .main
        ) { notification in
            let deadline = (notification.object as? String).flatMap(TimeInterval.init)
            Task { @MainActor in self.update(deadline) }
        }
    }

    func refreshDialogue() {
        guard isActive else { return }
        render(active: true, statusText: lastStatusText)
    }

    func takeBackControl() {
        Self.writeRevokeMarker()
        lastStatusText = "You took back control"
        update(nil, statusText: "You took back control")
    }

    private func stopMonitors() {
        dialogueTimer?.invalidate(); dialogueTimer = nil
        if let m = globalKeyMon { NSEvent.removeMonitor(m); globalKeyMon = nil }
        if let m = localKeyMon { NSEvent.removeMonitor(m); localKeyMon = nil }
    }

    private func startMonitors() {
        stopMonitors()
        globalKeyMon = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
            }
        }
        localKeyMon = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
                return nil
            }
            return e
        }
        dialogueTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { _ in
            Task { @MainActor in
                IdeStore.shared.refreshState()
                MacControlIndicator.shared.refreshDialogue()
            }
        }
    }

    private func render(active: Bool, statusText: String) {
        let width: CGFloat = active ? 460 : 360
        let height: CGFloat = active ? 82 : 54
        let window = panel ?? NSPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                                      styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel = window
        window.level = .statusBar
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.isOpaque = false; window.backgroundColor = .clear
        window.hasShadow = true; window.ignoresMouseEvents = !active
        window.setContentSize(NSSize(width: width, height: height))
        if active {
            let line = IdeStore.shared.activeControlDialogue
            window.contentView = NSHostingView(rootView:
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 10) {
                        Image(systemName: "cursorarrow").foregroundStyle(Ink.honey)
                        Text("Hive is using mouse & keyboard")
                            .font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color.white)
                        Spacer(minLength: 6)
                        Button { [weak self] in
                            self?.takeBackControl()
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "hand.raised.fill").font(.system(size: 11, weight: .semibold))
                                Text("Take back · ⌃⌥⎋").font(.system(size: 12, weight: .semibold))
                            }
                            .foregroundStyle(Color.white)
                            .padding(.horizontal, 10).padding(.vertical, 5)
                            .background(Color.red.opacity(0.88), in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Text(line.isEmpty ? "Working…" : line)
                        .font(.system(size: 12.5))
                        .foregroundStyle(Color.white.opacity(0.85))
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .frame(width: width, height: height)
                .background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        } else {
            window.contentView = NSHostingView(rootView:
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill")
                    Text(statusText).font(.system(size: 14, weight: .semibold))
                }.foregroundStyle(Color.green)
                    .frame(width: width, height: height).background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        }
        if let screen = NSScreen.main {
            let frame = screen.visibleFrame
            window.setFrameOrigin(NSPoint(x: frame.midX - width / 2, y: frame.maxY - height - 16))
        }
        window.orderFrontRegardless()
    }

    private func update(_ deadline: TimeInterval?, statusText: String = "You can use your Mac again") {
        expiry?.invalidate(); dismissal?.invalidate()
        let active = deadline.map { $0 > Date().timeIntervalSince1970 } ?? false
        isActive = active
        if active {
            lastStatusText = "You can use your Mac again"
            startMonitors()
        } else {
            stopMonitors()
        }
        render(active: active, statusText: statusText)
        if let deadline, active {
            expiry = Timer.scheduledTimer(withTimeInterval: max(0.1, deadline - Date().timeIntervalSince1970), repeats: false) { _ in
                Task { @MainActor in self.update(nil) }
            }
        } else {
            dismissal = Timer.scheduledTimer(withTimeInterval: 6, repeats: false) { _ in
                Task { @MainActor in self.panel?.orderOut(nil) }
            }
        }
    }
}

// Built-in floating prompt when a newer Hive.app is installed on disk, matching the Mac control overlay.
@MainActor
final class AppUpdateIndicator {
    static let shared = AppUpdateIndicator()
    private var panel: NSPanel?
    private var timer: Timer?
    private var observers: [NSObjectProtocol] = []
    private var dismissedVersion = ""
    private var shownVersion = ""

    nonisolated static func pendingVersion(running: String, disk: String, dismissed: String) -> String? {
        let r = running.trimmingCharacters(in: .whitespacesAndNewlines)
        let d = disk.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !r.isEmpty, !d.isEmpty, d != r, d != dismissed else { return nil }
        return d
    }

    nonisolated static func readBundleVersion(at appPath: String) -> String {
        let plist = URL(fileURLWithPath: appPath).appendingPathComponent("Contents/Info.plist")
        guard let dict = NSDictionary(contentsOf: plist) else { return "" }
        return (dict["CFBundleShortVersionString"] as? String) ?? (dict["CFBundleVersion"] as? String) ?? ""
    }

    func start() {
        let bundlePath = Bundle.main.bundleURL.standardizedFileURL.path
        guard bundlePath == HiveInstance.installedApp else { return }
        let running = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
            ?? (Bundle.main.infoDictionary?["CFBundleVersion"] as? String) ?? ""
        let check: @MainActor () -> Void = { [weak self] in
            guard let self else { return }
            let disk = Self.readBundleVersion(at: HiveInstance.installedApp)
            if let version = Self.pendingVersion(running: running, disk: disk, dismissed: self.dismissedVersion) {
                self.show(version: version)
            } else if disk == running {
                self.hide()
            }
        }
        observers.append(DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.update"), object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        observers.append(NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in Task { @MainActor in check() } })
        timer = Timer.scheduledTimer(withTimeInterval: 30, repeats: true) { _ in
            Task { @MainActor in check() }
        }
        check()
    }

    private func show(version: String) {
        guard shownVersion != version || panel?.isVisible != true else { return }
        shownVersion = version
        let window = panel ?? NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 420, height: 56),
            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false
        )
        panel = window
        window.level = .floating
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        window.isOpaque = false; window.backgroundColor = .clear
        window.hasShadow = true; window.ignoresMouseEvents = false
        window.contentView = NSHostingView(rootView:
            HStack(spacing: 12) {
                Image(systemName: "arrow.down.circle.fill").foregroundStyle(Ink.honey)
                Text("Hive \(version) is ready").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color.white)
                Spacer(minLength: 4)
                Button("Later") { [weak self] in
                    self?.dismissedVersion = version
                    self?.hide()
                }.buttonStyle(HandPlain()).font(.system(size: 12.5, weight: .medium)).foregroundStyle(Color.white.opacity(0.75))
                Button("Update & Relaunch") { [weak self] in
                    self?.relaunch()
                }.buttonStyle(HandPlain()).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Color.black)
                    .padding(.horizontal, 10).padding(.vertical, 5).background(Ink.honey, in: Capsule())
            }.padding(.horizontal, 14)
                .frame(width: 420, height: 56).background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
        )
        if let screen = NSScreen.main {
            let frame = screen.visibleFrame
            window.setFrameOrigin(NSPoint(x: frame.midX - 210, y: frame.maxY - 72))
        }
        window.orderFrontRegardless()
    }

    private func hide() {
        shownVersion = ""
        panel?.orderOut(nil)
    }

    private func relaunch() {
        hide()
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        p.arguments = ["-g", "-n", HiveInstance.installedApp, "--args", "--replace", "--background"]
        try? p.run()
    }
}

@_silgen_name("proc_pidpath")
private func hiveProcPidPath(_ pid: Int32, _ buffer: UnsafeMutableRawPointer, _ bufferSize: UInt32) -> Int32

enum HiveInstance {
    enum Action: Equatable { case launch, focusExisting, replaceExisting }

    static let installedApp = "/Applications/Hive.app"

    static func shouldStartInBackground(arguments: [String]) -> Bool {
        arguments.contains("--background") || arguments.contains("--replace")
    }

    static func shouldSelfInstall(bundlePath: String, home: String = NSHomeDirectory()) -> Bool {
        let p = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        guard p.hasSuffix(".app"), p != installedApp else { return false }
        let prefixes = ["/Volumes/", home + "/Downloads/", home + "/Desktop/"]
        return p.contains("/AppTranslocation/") || prefixes.contains(where: { p.hasPrefix($0) })
    }

    static func resolveDuplicate(
        replace: Bool,
        myBundlePath: String,
        myExecutablePath: String,
        otherExecutablePaths: [String]
    ) -> Action {
        guard !otherExecutablePaths.isEmpty else { return .launch }
        if replace { return .replaceExisting }
        let myBundle = URL(fileURLWithPath: myBundlePath).standardizedFileURL.path
        let myExe = URL(fileURLWithPath: myExecutablePath).standardizedFileURL.path
        let others = otherExecutablePaths.map { $0.isEmpty ? "" : URL(fileURLWithPath: $0).standardizedFileURL.path }
        if others.allSatisfy({ $0 == myExe }) { return .focusExisting }
        if myBundle != installedApp && others.contains(where: { $0.hasPrefix(installedApp + "/") }) {
            return .focusExisting
        }
        return .replaceExisting
    }

    private static func executablePath(for app: NSRunningApplication) -> String {
        var buf = [CChar](repeating: 0, count: 4096)
        let capacity = UInt32(buf.count - 1)
        let len = buf.withUnsafeMutableBytes { hiveProcPidPath(app.processIdentifier, $0.baseAddress!, capacity) }
        if len > 0 { return String(cString: buf) }
        return app.executableURL?.standardizedFileURL.path ?? app.bundleURL?.standardizedFileURL.path ?? ""
    }

    @discardableResult
    static func installToApplicationsIfNeeded() -> Bool {
        let here = Bundle.main.bundleURL.standardizedFileURL
        guard shouldSelfInstall(bundlePath: here.path) else { return false }
        let dest = URL(fileURLWithPath: installedApp)
        let staged = URL(fileURLWithPath: installedApp + ".new")
        let old = URL(fileURLWithPath: "/Applications/Hive.old")
        let fm = FileManager.default
        try? fm.removeItem(at: staged)
        let copy = Process()
        copy.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
        copy.arguments = ["--noqtn", here.path, staged.path]
        guard (try? copy.run()) != nil else { return false }
        copy.waitUntilExit()
        guard copy.terminationStatus == 0 else { try? fm.removeItem(at: staged); return false }
        try? fm.removeItem(at: old)
        var movedOld = false
        if fm.fileExists(atPath: dest.path) {
            do { try fm.moveItem(at: dest, to: old); movedOld = true }
            catch { try? fm.removeItem(at: staged); return false }
        }
        do {
            try fm.moveItem(at: staged, to: dest)
        } catch {
            if movedOld { try? fm.moveItem(at: old, to: dest) }
            try? fm.removeItem(at: staged)
            return false
        }
        if movedOld { try? fm.removeItem(at: old) }
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        open.arguments = ["-g", "-n", dest.path, "--args", "--replace", "--background"]
        guard (try? open.run()) != nil else { return false }
        open.waitUntilExit()
        guard open.terminationStatus == 0 else { return false }
        if here.path.hasPrefix("/Volumes/") {
            let vol = here.deletingLastPathComponent().path
            let detach = Process()
            detach.executableURL = URL(fileURLWithPath: "/bin/sh")
            detach.arguments = ["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet", vol]
            try? detach.run()
        }
        return true
    }

    static func enforceSingleInstance() {
        guard let bid = Bundle.main.bundleIdentifier, !bid.isEmpty else { return }
        let me = ProcessInfo.processInfo.processIdentifier
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: bid)
            .filter { $0.processIdentifier != me && !$0.isTerminated }
        guard !others.isEmpty else { return }
        let action = resolveDuplicate(
            replace: CommandLine.arguments.contains("--replace"),
            myBundlePath: Bundle.main.bundleURL.path,
            myExecutablePath: Bundle.main.executablePath ?? "",
            otherExecutablePaths: others.map { executablePath(for: $0) }
        )
        switch action {
        case .launch:
            return
        case .focusExisting:
            if !shouldStartInBackground(arguments: CommandLine.arguments) {
                DistributedNotificationCenter.default().post(name: .init("com.agenticaiuw.hive.showWindow"), object: nil)
                let preferred = others.first(where: { executablePath(for: $0).hasPrefix(installedApp + "/") }) ?? others[0]
                preferred.activate(options: [])
            }
            exit(0)
        case .replaceExisting:
            DistributedNotificationCenter.default().post(name: .init("com.agenticaiuw.hive.quitForReplace"), object: nil)
            for app in others { _ = app.terminate() }
            let deadline = Date().addingTimeInterval(3.0)
            while Date() < deadline && others.contains(where: { !$0.isTerminated }) {
                Thread.sleep(forTimeInterval: 0.05)
            }
            for app in others where !app.isTerminated { _ = app.forceTerminate() }
            let killDeadline = Date().addingTimeInterval(1.0)
            while Date() < killDeadline && others.contains(where: { !$0.isTerminated }) {
                Thread.sleep(forTimeInterval: 0.05)
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var daemon: Process?
    var allowFullQuit = false
    var suppressInitialWindow = HiveInstance.shouldStartInBackground(arguments: CommandLine.arguments)
    var openMainWindowAction: (() -> Void)?

    private func mainWindows(excluding: NSWindow? = nil) -> [NSWindow] {
        NSApp.windows.filter { $0 != excluding && !($0 is NSPanel) && $0.canBecomeMain }
    }

    func hideToMenuBar() {
        for w in mainWindows() { w.close() }
        if NSApp.activationPolicy() != .accessory {
            NSApp.setActivationPolicy(.accessory)
        }
    }

    func showDesktopWindow() {
        suppressInitialWindow = false
        if NSApp.activationPolicy() != .regular {
            NSApp.setActivationPolicy(.regular)
        }
        if let existing = mainWindows().first {
            existing.makeKeyAndOrderFront(nil)
        } else {
            openMainWindowAction?()
        }
        NSApp.activate(ignoringOtherApps: true)
    }

    func quitCompletely() {
        allowFullQuit = true
        NSApp.terminate(nil)
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        if suppressInitialWindow {
            NSApp.setActivationPolicy(.accessory)
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "") + "/hive"
        if FileManager.default.isExecutableFile(atPath: bin) {
            let p = Process()
            p.executableURL = URL(fileURLWithPath: bin)
            p.arguments = ["daemon"]
            p.environment = ProcessInfo.processInfo.environment.merging(["HIVE_APP_PID": "\(ProcessInfo.processInfo.processIdentifier)"]) { _, new in new }
            try? p.run()
            daemon = p
        }
        if suppressInitialWindow {
            hideToMenuBar()
            DispatchQueue.main.async { [weak self] in
                guard let self, self.suppressInitialWindow else { return }
                self.hideToMenuBar()
            }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { [weak self] note in
            guard let self, let closing = note.object as? NSWindow, !(closing is NSPanel), closing.canBecomeMain else { return }
            DispatchQueue.main.async {
                if !self.mainWindows(excluding: closing).contains(where: { $0.isVisible }) {
                    NSApp.setActivationPolicy(.accessory)
                }
            }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willPowerOffNotification, object: nil, queue: .main) { [weak self] _ in
            self?.allowFullQuit = true
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("com.agenticaiuw.hive.quitForReplace"), object: nil, queue: .main) { [weak self] _ in
            self?.allowFullQuit = true
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("com.agenticaiuw.hive.showWindow"), object: nil, queue: .main) { [weak self] _ in
            self?.showDesktopWindow()
        }
        Task { @MainActor in MacControlIndicator.shared.start(); AppUpdateIndicator.shared.start(); QuickBar.shared.start(); VoiceEngine.shared.warmup() }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if allowFullQuit || NSApp.activationPolicy() != .regular { return .terminateNow }
        hideToMenuBar()
        return .terminateCancel
    }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showDesktopWindow() }
        return true
    }
    func applicationWillTerminate(_ notification: Notification) { VoiceEngine.shared.shutdown() }
}

@main
enum HiveEntry {
    static func main() {
        if CommandLine.arguments.count >= 3 && CommandLine.arguments[1] == "apple" { runAppleEventKit(CommandLine.arguments[2]); exit(0) }
        if HiveInstance.installToApplicationsIfNeeded() { exit(0) }
        HiveInstance.enforceSingleInstance()
        if let font = Bundle.main.url(forResource: "inter", withExtension: "woff2") { CTFontManagerRegisterFontsForURL(font as CFURL, .process, nil) }
        HiveIDEApp.main()
    }
}

private struct QuietWindowSuppressor: NSViewRepresentable {
    let delegate: AppDelegate
    final class Probe: NSView {
        weak var delegate: AppDelegate?
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            super.viewWillMove(toWindow: newWindow)
            guard let w = newWindow, let d = delegate, d.suppressInitialWindow else { return }
            w.alphaValue = 0
            DispatchQueue.main.async {
                guard d.suppressInitialWindow else { w.alphaValue = 1; return }
                w.orderOut(nil)
                w.close()
                w.alphaValue = 1
                NSApp.setActivationPolicy(.accessory)
            }
        }
    }
    func makeNSView(context: Context) -> Probe { let v = Probe(); v.delegate = delegate; return v }
    func updateNSView(_ v: Probe, context: Context) { v.delegate = delegate }
}

struct HiveIDEApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @Environment(\.openWindow) private var openWindow
    // Hive's own icon in the menu bar, at menu-bar size.
    static let menuIcon: NSImage = {
        let icon = NSApp.applicationIconImage ?? NSImage()
        return NSImage(size: NSSize(width: 18, height: 18), flipped: false) { rect in
            NSBezierPath(roundedRect: rect, xRadius: 4.5, yRadius: 4.5).addClip(); icon.draw(in: rect); return true
        }
    }()
    var body: some Scene {
        WindowGroup("Hive", id: "main") {
            ContentView(s: IdeStore.shared)
                .frame(minWidth: 900, minHeight: 600)
                .background(QuietWindowSuppressor(delegate: delegate))
                .onAppear {
                    delegate.openMainWindowAction = { openWindow(id: "main") }
                    if delegate.suppressInitialWindow {
                        delegate.hideToMenuBar()
                    }
                }
        }
            .defaultSize(width: 1240, height: 800).windowStyle(.hiddenTitleBar)
            .commands {
                CommandGroup(replacing: .appTermination) {
                    Button("Close to Menu Bar") { delegate.hideToMenuBar() }.keyboardShortcut("q")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Session") { IdeStore.shared.newChat() }.keyboardShortcut("n")
                    Button("Open Folder…") { IdeStore.shared.addProjectFolder() }.keyboardShortcut("o")
                }
                CommandGroup(after: .toolbar) {
                    Button("Ideas") { IdeStore.shared.openHive() }.keyboardShortcut("1")
                    Button("Agents") { IdeStore.shared.show(.agents) }.keyboardShortcut("2")
                    Button("Changes") { IdeStore.shared.toggleChanges() }.keyboardShortcut("d")
                    Button("Terminal") { IdeStore.shared.showTerm.toggle() }.keyboardShortcut("j")
                    Button("Refresh") { IdeStore.shared.refreshAll() }.keyboardShortcut("r")
                }
            }
        MenuBarExtra {
            Button("Dictate Everywhere (fn)") { VoiceEngine.shared.toggle(.superwhisper) }
            Button("Quick Bar (fn+Shift)") { QuickBar.shared.toggle() }
            Button("Open Hive") {
                delegate.openMainWindowAction = { openWindow(id: "main") }
                delegate.showDesktopWindow()
            }
            Divider()
            Button("Quit Hive Completely") { delegate.quitCompletely() }
        } label: {
            Image(nsImage: Self.menuIcon)
                .onAppear { delegate.openMainWindowAction = { openWindow(id: "main") } }
        }
    }
}
