import Foundation
// MARK: - Safe JSON Serialization & Models
private func sanitizeJSONValue(_ v: Any) -> Any {
    if v is NSNull || v is String { return v }
    if let n = v as? NSNumber { return (CFGetTypeID(n) == CFBooleanGetTypeID() || n.doubleValue.isFinite) ? n : 0 }
    if let d = v as? Double { return d.isFinite ? d : 0 }; if let f = v as? Float { return f.isFinite ? f : 0 }
    if let a = v as? [Any] { return a.map(sanitizeJSONValue) }; if let d = v as? [String: Any] { return d.mapValues(sanitizeJSONValue) }
    return "\(v)"
}
/// Validates and sanitizes values before JSON encoding so primitives, NSNull, and NaN never throw ObjC `NSInvalidArgumentException`.
func safeJSONData(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> Data? {
    if JSONSerialization.isValidJSONObject(obj) { return try? JSONSerialization.data(withJSONObject: obj, options: options) } // @rule-exempt:hive.no-raw-swift-json-serialization reason="validated by isValidJSONObject inside safeJSONData"
    let c = sanitizeJSONValue(obj)
    let ok = options.contains(.fragmentsAllowed) ? (c is String || c is NSNumber || c is NSNull || JSONSerialization.isValidJSONObject(c)) : JSONSerialization.isValidJSONObject(c)
    return ok ? (try? JSONSerialization.data(withJSONObject: c, options: options)) : nil // @rule-exempt:hive.no-raw-swift-json-serialization reason="sanitized and validated inside safeJSONData"
}
func safeJSONString(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> String? { safeJSONData(obj, options: options).flatMap { String(data: $0, encoding: .utf8) } }
struct QuotaBucket: Identifiable, Equatable {
    let id, label, window, resetTime: String; let remainingPct: Int
    init(_ d: [String: Any]) {
        id = d["id"] as? String ?? UUID().uuidString; label = d["label"] as? String ?? ""; window = d["window"] as? String ?? ""
        remainingPct = max(0, min(100, (d["remaining_pct"] as? NSNumber)?.intValue ?? 0))
        let fmt = DateFormatter(); fmt.dateFormat = "MMM d, h:mm a"
        if let iso = d["reset_time"] as? String, !iso.isEmpty { resetTime = ISO8601DateFormatter().date(from: iso).map { "Resets \(fmt.string(from: $0))" } ?? iso }
        else if let ep = (d["resets_at"] as? NSNumber)?.doubleValue, ep > 0 { resetTime = "Resets \(fmt.string(from: Date(timeIntervalSince1970: ep)))" }
        else { resetTime = "" }
    }
}
struct ProviderQuota: Equatable {
    let source, plan: String; let buckets: [QuotaBucket]
    init(_ d: [String: Any]) { source = d["source"] as? String ?? ""; plan = d["plan"] as? String ?? ""; buckets = (d["buckets"] as? [[String: Any]] ?? []).map(QuotaBucket.init) }
}
struct ProviderInfo: Identifiable {
    let id, label: String
    var installed = true, signedIn = false, isDefault = false
    var defaultModel = "", defaultEffort = ""
    var detail = "", loginUrl = "", loginCode = "", loginError = ""
    var needsCode = false, pending = false
}
struct ChatEntry: Identifiable, Equatable {
    let id: Int
    var who, text: String
    var task = 0, tag = "", detail = ""
    var stepKind = "", stepBadge = "", stepInput = "", stepOutput = ""
    var stepAdded = 0, stepRemoved = 0, stepDiff = ""
    var originTask = 0, truncated = false
    var at: Int64 = 0, delivery = ""
    var needsKind = ""
    var inputLabel: String? {
        switch who {
        case "session input": return "Agent instructions"
        default: return nil
        }
    }
    var fullInputPath: String? {
        guard truncated, originTask > 0, inputLabel != nil else { return nil }
        return "/api/tasks/\(originTask)/inputs/\(id)"
    }
}
struct ProjectItem: Identifiable, Equatable {
    var id: String { slug }
    let slug, title, path: String
    var status: String = "active"
    var leadAgentId: Int = 0
    var leadTaskId: Int = 0
    var hasFolder: Bool
    var vmPath: String
    var defaultNodes: [String]
    var doneCount: Int = 0
    var unreadDoneCount: Int = 0
    var subagentOwnerWaitingCount: Int = 0
    var lastOutcomeAt: Int64 = 0
    var createdAt: Int64 = 0
    init(slug: String, title: String, path: String, status: String = "active", leadAgentId: Int = 0, leadTaskId: Int = 0, hasFolder: Bool? = nil, vmPath: String = "", defaultNodes: [String] = [], doneCount: Int = 0, unreadDoneCount: Int = 0, subagentOwnerWaitingCount: Int = 0, lastOutcomeAt: Int64 = 0, createdAt: Int64 = 0) {
        self.slug = slug; self.title = title; self.path = path
        self.status = status
        self.leadAgentId = leadAgentId; self.leadTaskId = leadTaskId
        self.vmPath = vmPath; self.defaultNodes = defaultNodes
        self.hasFolder = hasFolder ?? (!path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !vmPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        self.doneCount = doneCount; self.unreadDoneCount = unreadDoneCount
        self.subagentOwnerWaitingCount = subagentOwnerWaitingCount
        self.lastOutcomeAt = lastOutcomeAt; self.createdAt = createdAt
    }
}
func hiveNeedsKindLabel(_ raw: String, isError: Bool = false) -> String {
    switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
    case "owner": return "Waiting for your input"
    case "parent": return "Waiting on lead"
    case "harness": return "Paused by check"
    case "error": return "Stopped with error"
    default: return isError ? "Stopped with error" : "Waiting for your input"
    }
}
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
struct ClarifyOption: Identifiable, Equatable { var id: Int { index }; let index: Int; let label, detail: String; let recommended: Bool }
struct ClarifyField: Identifiable, Equatable {
    let id, label, kind: String; let options: [String]; let defaultValue, placeholder, hint: String; let required: Bool
    static func normalizedKind(_ raw: String, hasOptions: Bool) -> String {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "choice", "select", "radio", "pills": "choice"; case "multi", "multiselect", "multi_choice": "multi"
        case "toggle", "bool", "boolean", "switch": "toggle"; case "confirm", "checkbox", "check": "confirm"
        case "textarea", "multiline", "long_text": "textarea"; case "text", "string", "input": "text"
        default: hasOptions ? "choice" : "text"
        }
    }
    static func parseList(_ raw: Any?) -> [ClarifyField] {
        guard let arr = raw as? [[String: Any]] else { return [] }
        func s(_ d: [String: Any], _ ks: [String]) -> String { for k in ks { if let t = (d[k] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty { return t }; if let b = d[k] as? Bool { return b ? "true" : "false" }; if let n = d[k] as? NSNumber { return CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue }; if let a = d[k] as? [String], !a.isEmpty { return a.joined(separator: ", ") } }; return "" }
        var seen: Set<String> = []
        return arr.enumerated().compactMap { i, item in
            let lbl = s(item, ["label", "title", "name"]), rid = s(item, ["id", "key", "name"]), id = rid.isEmpty ? "field_\(i)" : rid
            guard (!lbl.isEmpty || !rid.isEmpty), seen.insert(id).inserted else { return nil }
            let opts: [String] = (item["options"] as? [Any] ?? []).compactMap { if let t = ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty { return t }; return ($0 as? [String: Any]).flatMap { let t = s($0, ["label", "value", "title"]); return t.isEmpty ? nil : t } }
            return ClarifyField(id: id, label: lbl.isEmpty ? id : lbl, kind: normalizedKind(s(item, ["kind", "type"]), hasOptions: !opts.isEmpty), options: opts, defaultValue: s(item, ["default_value", "defaultValue", "default", "value"]), placeholder: s(item, ["placeholder"]), hint: s(item, ["hint", "help", "description"]), required: (item["required"] as? Bool) ?? (((item["required"] as? NSNumber)?.intValue ?? 0) != 0))
        }
    }
}
struct ClarifyPrompt: Equatable {
    let id, taskId: Int; let question, why: String; let options: [ClarifyOption]; let fields: [ClarifyField]; let submitLabel: String
    static func parse(_ raw: Any?, fallbackTaskId: Int = 0) -> ClarifyPrompt? {
        guard let d = raw as? [String: Any] else { return nil }
        let opts: [ClarifyOption] = (d["options"] as? [[String: Any]] ?? []).enumerated().compactMap { i, o in let l = (o["label"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines); return l.isEmpty ? nil : ClarifyOption(index: i, label: l, detail: o["detail"] as? String ?? "", recommended: (o["recommended"] as? Bool) ?? false) }
        let fields = ClarifyField.parseList(d["fields"]), q = (d["question"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines), w = (d["why"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !opts.isEmpty || !fields.isEmpty || !q.isEmpty else { return nil }
        return ClarifyPrompt(id: (d["id"] as? NSNumber)?.intValue ?? 0, taskId: (d["task_id"] as? NSNumber)?.intValue ?? fallbackTaskId, question: q, why: w, options: opts, fields: fields, submitLabel: ((d["submit_label"] as? String) ?? (d["submitLabel"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
    }
}
struct SessionTag: Equatable {
    let name: String
    let isFolder: Bool
    let detail: String
}

struct TaskItem: Identifiable, Equatable {
    let id: Int; var title: String; var status: String; var project: String; var need: String; var updated: Int64
    var sessionTitle = ""
    var why = "", quote = "", outcome = "", progress = "", lastLog = "", lastLogWho = "", mode = "", device = ""
    var sourceNode = "", origin = ""
    var originLabel: String {
        let o = origin.trimmingCharacters(in: .whitespacesAndNewlines)
        if !o.isEmpty { return "From \(o)" }
        let low = sourceNode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if low.hasPrefix("phone") || low.contains("iphone") || low.contains("android") || low.contains("mobile") || low == "ios" || low.hasPrefix("ios:") { return "From Mobile" }
        if low.contains("browser") { return "From Browser" }
        return ""
    }
    var originIcon: String {
        switch originLabel {
        case "From Mobile": return "iphone"
        case "From Browser": return "globe"
        default: return ""
        }
    }
    var codexThreadID: UUID? {
        guard agentRole == "external" || mode == "external", agentName.hasPrefix("codex:") else { return nil }
        return UUID(uuidString: String(agentName.dropFirst("codex:".count)))
    }

    mutating func applyChatName(from names: [String: String]) {
        localChatName = codexThreadID.flatMap { names[$0.uuidString.lowercased()] }
    }

    var topic: String? {
        if title.hasPrefix("Index My Life (Incremental") { return "Index My Life" }
        return nil
    }
    var localChatName: String? = nil
    var hiveTitle: String { sessionTitle.isEmpty ? title : sessionTitle }
    var displayTitle: String { localChatName ?? hiveTitle }
    var hasView = false, workspaceDecision = false, question = "", viewRev: Int64 = 0, parentTaskId = 0, handoffFrom = ""
    var agentId = 0, agentRole = "", agentKind = "", agentName = "", provider = "", agentModel = "", agentEffort = ""
    var isSubagentTask: Bool {
        parentTaskId > 0 || !handoffFrom.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || agentRole == "subagent" || mode == "subagent"
    }
    var toolCalls = 0, toolErrors = 0, tokens = 0
    var checksPassed = 0, checksFailed = 0, diffStat = "", contextInjectTrigger = "", contextInjectNote = "", contextInjectRules: [Int] = [], contextInjectCount = 0
    var clarifyOptions: [ClarifyOption] = []
    var clarifyTaskId = 0
    var needsIsError: Bool? = nil
    var hasPendingApproval = false
    var isSystemService = false
    var isSessionRoot = false
    var reviewedAt: Int64 = 0
    var checkedAt: Int64 = 0
    var checkedLogId = 0
    var unreadUpdates = 0
    var pendingInboxCount = 0
    var pinned = false
    var outcomeComplete = false
    var hasOutcomeHtml = false
    var hasOutcomeDiff = false
    var dependsOn: [Int] = []
    var dependsOnTitles: [String] = []
    var followsUpId = 0
    var threadRootId = 0
    var estimatedMins = 0; var startedAt: Int64 = 0; var completedAt: Int64 = 0
    var assignee = "agent"; var dueAt: Int64 = 0; var activeMins: Double = 0; var humanWaitMins: Double = 0; var timingPaused = false
    var clarifyId = 0; var clarifyFields: [ClarifyField] = []; var clarifySubmitLabel = ""
    var sessionIsExternal = false; var executionTarget = ""
    var needsKind = ""
    var subagentOwnerWaitingCount = 0
    var subagentWaitingCount = 0
    var subagentErrorCount = 0
    var waitingSubagentIds: [String] = []
    var outcomeAt: Int64 = 0
    var at: Int64 = 0
    var effectiveOutcomeAt: Int64 { outcomeAt > 0 ? outcomeAt : (status == "done" ? completedAt : 0) }
    var isPausedNonOwner: Bool {
        let k = needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return status == "needs" && (k == "parent" || k == "harness")
    }
    var isOwnerWaitingTask: Bool {
        guard status == "needs" else { return false }
        let k = needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return k == "owner" || (k.isEmpty && !effectiveNeedsIsError)
    }
    var blockedBy: [Int] { status == "waiting_on" ? dependsOn : [] }
    var isActionableOwnerTask: Bool {
        isOwnerTask && !["done", "dropped", "waiting_on"].contains(status) && blockedBy.isEmpty
    }
    var countsAsWaiting: Bool {
        (status == "needs" && !isPausedNonOwner) || subagentOwnerWaitingCount > 0 || isActionableOwnerTask
    }
    var needsStatusLabel: String {
        hiveNeedsKindLabel(needsKind, isError: effectiveNeedsIsError)
    }
    var clarifyPrompt: ClarifyPrompt? {
        guard !clarifyFields.isEmpty || !clarifyOptions.isEmpty || !question.isEmpty else { return nil }
        return ClarifyPrompt(id: clarifyId, taskId: clarifyTaskId > 0 ? clarifyTaskId : id, question: question, why: why, options: clarifyOptions, fields: clarifyFields, submitLabel: clarifySubmitLabel)
    }
    var isOwnerTask: Bool { assignee == "owner" }
    static func formatDuration(_ secs: Int64) -> String {
        let s = max(0, secs)
        if s < 60 { return "\(s)s" }
        let m = s / 60, rem = s % 60
        if m < 60 { return rem > 0 ? "\(m)m \(rem)s" : "\(m)m" }
        let h = m / 60, rm = m % 60
        return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
    }
    func honestTiming(nowMs: Int64) -> (active: String, state: String) {
        let activeSecs: Int64 = activeMins > 0 ? Int64((activeMins * 60.0).rounded()) : (startedAt > 0 && !timingPaused && status != "needs" && status != "waiting_on" ? max(0, ((status == "done" ? max(completedAt, updated) : nowMs) - startedAt) / 1000) : 0)
        let activeStr = activeSecs > 0 ? "\(Self.formatDuration(activeSecs)) active" : (estimatedMins > 0 ? "Est \(Self.formatDuration(Int64(estimatedMins) * 60))" : "")
        let stateStr = isOwnerWaitingTask ? "Waiting on you" : (status == "needs" ? needsStatusLabel : (status == "waiting_on" ? "Up next" : (status == "working" ? "Running" : "")))
        return (activeStr, stateStr)
    }
    func timingBadge(nowMs: Int64) -> String {
        if activeMins > 0 || timingPaused { let h = honestTiming(nowMs: nowMs); return [h.active, h.state].filter { !$0.isEmpty }.joined(separator: " — ") }
        let est = estimatedMins > 0 ? "Est \(Self.formatDuration(Int64(estimatedMins) * 60))" : ""
        let actual: String = {
            if status == "done", startedAt > 0 {
                let end = completedAt >= startedAt ? completedAt : (updated >= startedAt ? updated : 0)
                if end >= startedAt { return "Took \(Self.formatDuration((end - startedAt) / 1000))" }
            }
            if status != "done" && status != "dropped", startedAt > 0 {
                let elapsed = max(0, nowMs - startedAt) / 1000
                return "Elapsed \(Self.formatDuration(elapsed))"
            }
            return ""
        }()
        if !est.isEmpty && !actual.isEmpty { return "\(est) / \(actual)" }
        return !actual.isEmpty ? actual : est
    }
    var isExternalSession: Bool {
        if ["worker", "subagent", "orchestrator"].contains(agentRole) { return false }
        if agentId > 0 && !sessionIsExternal { return false }
        return agentRole == "external" || mode == "external" || sessionIsExternal
    }
    var canRetire: Bool { status != "dropped" }
    var isBackgroundService: Bool { isSystemService || title.hasPrefix("Index My Life (Incremental") }
    var effectiveNeedsIsError: Bool {
        guard status != "waiting_on" else { return false }
        return needsIsError ?? (status == "queued" && !why.isEmpty)
    }
    var statusLabel: String {
        switch status {
        case "waiting_on": return "Up next"
        case "needs": return effectiveNeedsIsError ? "Needs attention" : (clarifyOptions.isEmpty ? "Waiting" : "Choose")
        case "working": return "Working"
        case "done": return "Done"
        case "open": return "Queued"
        case "queued": return "Queued"
        case "idle": return (completedAt > 0 && !outcome.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) ? "Done" : "Paused"
        case "dropped": return "Dropped"
        default: return status.capitalized
        }
    }
    var isProviderError: Bool {
        guard effectiveNeedsIsError else { return false }
        let combined = "\(why) \(need)".lowercased()
        let gateMarkers = ["completion check", "missing workspace", "stale workspace", "anti-bloat", "unverified edit", "unrecovered failure", "protected path", "check_cmd failed", "not a model or quota issue"]
        if gateMarkers.contains(where: { combined.contains($0) }) { return false }
        return true
    }
    var decisionPrompt: String { [question, need, why, title].first { !$0.isEmpty } ?? "" }
    var homeHeading: String { status == "needs" ? decisionPrompt : displayTitle }
    var homeDetail: String {
        if status == "needs" {
            // A clipped first prompt isn't useful context for a concrete next action.
            if topic != nil && displayTitle == title { return "" }
            return displayTitle != homeHeading && (localChatName != nil || displayTitle.count < 48) ? displayTitle : ""
        }
        return [status == "working" ? progress : outcome, title, progress]
            .first { !$0.isEmpty && $0 != homeHeading && !$0.hasPrefix(homeHeading) } ?? ""
    }
    var needsSummary: String {
        let parts = [why, need].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard let first = parts.first else { return "" }
        if parts.count > 1 && !parts[1].localizedCaseInsensitiveContains(first.prefix(24)) { return "\(first) — \(parts[1])" }
        return first
    }
    // Who started it: an outside coding harness (never "Orchestrator"), a Direct session, or Hive.
    var sourceLabel: String {
        let name = agentName.lowercased()
        let harness = [("antigravity", "Antigravity"), ("claude", "Claude Code"), ("codex", "Codex"), ("cursor", "Cursor"), ("gemini", "Gemini CLI")].first { name.hasPrefix($0.0) }?.1
        if agentRole == "external" || mode == "external" || (agentRole != "worker" && name.contains(":") && harness != nil) { return harness ?? "External" }
        return mode == "direct" ? "Direct" : "Hive"
    }
    var harness: String { ["Hive", "Direct"].contains(sourceLabel) ? "Hive" : sourceLabel }
    var showsRepliesInWorkspace: Bool { id > 0 && !isExternalSession && harness == "Hive" }
    // The conversation it belongs to: tasks sharing an agent (or an outside harness session) are one session.
    var sessionKey: String? {
        if agentRole == "external" && !agentName.isEmpty { return "x:\(agentName)" }
        return agentId > 0 ? "a\(agentId)" : mode == "direct" ? "t\(id)" : nil
    }
    var groupKey: String { sessionKey ?? "t\(id)" }
    static func formatTokens(_ count: Int) -> String {
        guard count > 0 else { return "" }
        let posix = Locale(identifier: "en_US_POSIX")
        if count >= 1_000_000 {
            return String(format: "%.1fM tok", locale: posix, Double(count) / 1_000_000.0).replacingOccurrences(of: ".0M", with: "M")
        }
        if count >= 1_000 {
            return String(format: "%.1fk tok", locale: posix, Double(count) / 1_000.0).replacingOccurrences(of: ".0k", with: "k")
        }
        return "\(count) tok"
    }
    var proofStrip: (items: [String], help: String) {
        var parts: [String] = [], help: [String] = []
        if toolCalls > 0 {
            let err = toolErrors > 0 ? " (\(toolErrors) error\(toolErrors == 1 ? "" : "s"))" : ""
            let s = "\(toolCalls) tool\(toolCalls == 1 ? "" : "s")\(err)"
            parts.append(s); help.append(s)
        }
        if checksPassed > 0 {
            let s = "\(checksPassed) check\(checksPassed == 1 ? "" : "s") passed"
            parts.append(s); help.append("Checks passed: \(checksPassed)")
        }
        if checksFailed > 0 {
            let s = "\(checksFailed) check\(checksFailed == 1 ? "" : "s") failed"
            parts.append(s); help.append("Checks failed: \(checksFailed)")
        }
        let diff = diffStat.trimmingCharacters(in: .whitespacesAndNewlines)
        if !diff.isEmpty {
            parts.append(diff.components(separatedBy: " across ").first ?? diff)
            help.append("Diff: \(diff)")
        }
        if tokens > 0 {
            parts.append(Self.formatTokens(tokens))
            let exact = NumberFormatter.localizedString(from: NSNumber(value: tokens), number: .decimal)
            help.append("Tokens: \(exact)")
        }
        let trig = hiveTriggerLabel(contextInjectTrigger)
        let note = contextInjectNote.trimmingCharacters(in: .whitespacesAndNewlines)
        let ciCount = max(contextInjectRules.count, contextInjectCount)
        if !contextInjectRules.isEmpty {
            parts.append("\(ciCount) rule\(ciCount == 1 ? "" : "s") applied")
            help.append("\(ciCount) active rule\(ciCount == 1 ? "" : "s") applied" + (trig.isEmpty ? "" : " (\(trig))"))
        } else if ciCount > 0 {
            parts.append("\(ciCount) rule\(ciCount == 1 ? "" : "s") applied")
            help.append("\(ciCount) active rule\(ciCount == 1 ? "" : "s") applied" + (trig.isEmpty ? "" : " (\(trig))"))
        } else if !trig.isEmpty {
            parts.append("context injected (\(trig))")
            help.append("Trigger: \(trig)")
        } else if !note.isEmpty {
            parts.append(note)
        }
        if !note.isEmpty { help.append(note) }
        return (parts, help.joined(separator: "\n"))
    }
}
struct OutboundPreview: Equatable {
    let recipients, cc, bcc, subject, body, html, rawDetail, kind: String
    init(recipients: String = "", cc: String = "", bcc: String = "", subject: String = "", body: String = "", html: String = "", rawDetail: String = "", kind: String = "") {
        self.recipients = recipients; self.cc = cc; self.bcc = bcc; self.subject = subject
        self.body = body; self.html = html; self.rawDetail = rawDetail; self.kind = kind
    }
    var hasHtml: Bool { !html.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var hasHeaders: Bool { !recipients.isEmpty || !cc.isEmpty || !bcc.isEmpty || !subject.isEmpty }
    var isEmpty: Bool { recipients.isEmpty && cc.isEmpty && bcc.isEmpty && subject.isEmpty && body.isEmpty && html.isEmpty }
}

struct ApprovalItem: Identifiable, Equatable {
    static let askFirstActions: Set<String> = ["payment_card", "destructive_shell", "git_push", "install_addon", "publish_addon", "outbound_message", "publish_action", "restart_hive", "one_way_door"]
    let id: String; let taskId: Int; let agentId: Int; let tool, action, summary, targetApp, targetUrl, status: String
    let taskTitle: String, detail: String?, previewHtml: String; let canAlwaysAllow: Bool
    let directExec: Bool; let directExecSilent: Bool
    let project, folder, agentName, purpose: String
    init(id: String, taskId: Int, agentId: Int = 0, tool: String, action: String, summary: String, targetApp: String, targetUrl: String, status: String, taskTitle: String, detail: String?, previewHtml: String = "", canAlwaysAllow: Bool? = nil, directExec: Bool = false, directExecSilent: Bool = false, project: String = "", folder: String = "", agentName: String = "", purpose: String = "") {
        self.id = id; self.taskId = taskId; self.agentId = agentId; self.tool = tool; self.action = action; self.summary = summary
        self.targetApp = targetApp; self.targetUrl = targetUrl; self.status = status; self.taskTitle = taskTitle; self.detail = detail
        self.previewHtml = previewHtml
        self.canAlwaysAllow = canAlwaysAllow ?? !Self.askFirstActions.contains(action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        self.directExec = directExec; self.directExecSilent = directExecSilent
        self.project = project; self.folder = folder; self.agentName = agentName; self.purpose = purpose
    }
    var rescue: Bool { tool == "human_rescue" }
    func primaryActionLabel(hasEdits: Bool) -> String {
        if rescue { return "I finished this" }
        let a = action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if isOutbound { return hasEdits ? "Send edited" : (directExec ? "Send now" : "Approve & send") }
        if directExec && !hasEdits {
            switch a {
            case "restart_hive": return "Restart & Install Now"
            case "rename_session": return "Rename now"
            case "install_addon": return "Install now"
            case "publish_addon": return "Publish now"
            case "git_push": return "Push now"
            default: return "Run now"
            }
        }
        return hasEdits ? "Approve edited" : "Approve"
    }
    func primaryConsequence(hasEdits: Bool) -> String {
        if rescue { return "Pressing tells the agent you completed this step and to continue." }
        let a = action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if isOutbound {
            if hasEdits { return "Sends your edited text to the agent to deliver verbatim." }
            return directExec ? "Sends/publishes this exact content immediately." : "Lets the agent send/publish this exact content."
        }
        if directExec && !hasEdits {
            switch a {
            case "restart_hive": return "Runs the install script immediately and relaunches Hive (no extra agent turn)."
            case "rename_session": return "Renames this session immediately (no extra agent turn)."
            case "install_addon": return "Installs this add-on immediately."
            case "publish_addon": return "Publishes the sanitized add-on bundle to your live Marketplace immediately."
            case "git_push": return "Runs this git push immediately."
            default:
                return directExecSilent
                    ? "Runs this exact script immediately (no extra agent turn)."
                    : "Runs this exact script immediately, then reports the output to the agent."
            }
        }
        return "Tells the agent to proceed with this action."
    }
    var isOutbound: Bool {
        let a = action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return a == "outbound_message" || a == "publish_action" || tool == "publish_approval" || !previewHtml.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private static func hexVal(_ b: UInt8) -> UInt8? {
        switch b { case 48...57: return b - 48; case 65...70: return b - 55; case 97...102: return b - 87; default: return nil }
    }
    static func decodeQuery(_ s: String, plusAsSpace: Bool, keepEmailPlus: Bool = false) -> String {
        let bytes = Array(s.utf8); var out: [UInt8] = []; out.reserveCapacity(bytes.count); var i = 0
        while i < bytes.count {
            if bytes[i] == 37 && i + 2 < bytes.count, let h = hexVal(bytes[i + 1]), let l = hexVal(bytes[i + 2]) {
                out.append((h << 4) | l); i += 3; continue
            }
            if plusAsSpace && bytes[i] == 43 {
                var keep = false
                if keepEmailPlus && i > 0 {
                    let prev = bytes[i - 1], isLocal = (prev >= 48 && prev <= 57) || (prev >= 65 && prev <= 90) || (prev >= 97 && prev <= 122) || prev == 46 || prev == 95 || prev == 45
                    let tail = String(decoding: bytes[(i + 1)...], as: UTF8.self)
                    let seg = tail.split(whereSeparator: { ",; <>+".contains($0) }).first.map(String.init) ?? tail
                    keep = isLocal && (seg.contains("@") || seg.contains("%40")) && !seg.contains("%2C") && !seg.contains("%2c") && !seg.contains("%20") && !seg.contains("%3C")
                }
                out.append(keep ? 43 : 32)
            } else { out.append(bytes[i]) }
            i += 1
        }
        return String(decoding: out, as: UTF8.self).replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
    }
    static func friendlyHost(_ rawUrl: String) -> String {
        let h = (URL(string: rawUrl)?.host ?? "").lowercased().replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression)
        switch h {
        case "mail.google.com", "inbox.google.com": return "Gmail"
        case "outlook.live.com", "outlook.office.com", "outlook.office365.com", "outlook.cloud.microsoft": return "Outlook"
        case "mail.yahoo.com": return "Yahoo Mail"
        case "mail.proton.me", "mail.protonmail.com": return "Proton Mail"
        case "app.fastmail.com", "fastmail.com": return "Fastmail"
        case "x.com", "twitter.com": return "X"
        case "linkedin.com": return "LinkedIn"
        case "threads.net", "threads.com": return "Threads"
        default: return h
        }
    }
    static func isLikelyRawJS(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty, !t.hasPrefix("{") else { return false }
        let l = t.lowercased()
        let prefixes = ["(() =>", "(()=>{", "(()=>", "(function", "async (", "async(", "async function", "function ", "function(", "const ", "let ", "var ", "fetch(", "document.", "window.", "await "]
        if prefixes.contains(where: { l.hasPrefix($0) }) { return true }
        let markers = ["document.queryselector", "document.getelementbyid", ".dispatchevent(", "xmlhttprequest", "new formdata(", "=> {", "=>{"]
        if markers.contains(where: { l.contains($0) }) { return true }
        return (l.contains(".click()") && (l.contains("document.") || l.contains("queryselector") || l.contains("const ") || l.contains("let ")))
            || ((l.contains("fetch(") || l.contains("fetch (")) && (l.contains("method:") || l.contains("'post'") || l.contains("\"post\"") || l.contains("body:")))
    }
    static func decodeComposeURL(_ raw: String) -> OutboundPreview? {
        var cand = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if cand.lowercased().hasPrefix("page:") { cand = String(cand.dropFirst(5)).trimmingCharacters(in: .whitespacesAndNewlines) }
        guard let url = cand.split(whereSeparator: \.isWhitespace).first.map(String.init), !url.isEmpty else { return nil }
        let low = url.lowercased()
        let parsePairs: (String) -> [(String, String)] = { qs in
            qs.split(separator: "&").compactMap { part in
                let kv = part.split(separator: "=", maxSplits: 1)
                guard kv.count == 2 else { return nil }
                return (decodeQuery(String(kv[0]), plusAsSpace: true).trimmingCharacters(in: .whitespaces).lowercased(), String(kv[1]))
            }
        }
        if low.hasPrefix("mailto:") {
            let rest = String(url.dropFirst(7)), parts = rest.split(separator: "?", maxSplits: 1)
            var to = decodeQuery(String(parts[0]), plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines), cc = "", bcc = "", subj = "", body = ""
            if parts.count == 2 {
                for (k, v) in parsePairs(String(parts[1])) {
                    switch k {
                    case "to" where to.isEmpty: to = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "cc": cc = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "bcc": bcc = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "subject", "su": subj = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "body": body = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    default: break
                    }
                }
            }
            let p = OutboundPreview(recipients: to, cc: cc, bcc: bcc, subject: subj, body: body, rawDetail: url, kind: "email")
            return p.isEmpty ? nil : p
        }
        guard low.hasPrefix("http://") || low.hasPrefix("https://") else { return nil }
        let host = (URL(string: url)?.host ?? "").lowercased().replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression)
        let hashParts = url.split(separator: "#", maxSplits: 1), preHash = String(hashParts[0]), hashStr = hashParts.count > 1 ? String(hashParts[1]) : ""
        let qParts = preHash.split(separator: "?", maxSplits: 1), basePath = String(qParts[0]).lowercased()
        var pairs = qParts.count > 1 ? parsePairs(String(qParts[1])) : []
        if let hq = hashStr.split(separator: "?", maxSplits: 1).dropFirst().first { pairs.append(contentsOf: parsePairs(String(hq))) }
        guard !pairs.isEmpty else { return nil }
        let isMail = ["mail.google.com", "inbox.google.com", "mail.yahoo.com", "mail.proton.me", "mail.protonmail.com", "app.fastmail.com", "fastmail.com"].contains(host)
            || host.hasPrefix("outlook.") || host.hasPrefix("mail.") || host.hasPrefix("webmail.") || basePath.contains("/compose")
            || pairs.contains { ($0.0 == "view" && $0.1.lowercased() == "cm") || ($0.0 == "fs" && $0.1 == "1") }
            || (pairs.contains { $0.0 == "to" && ($0.1.contains("@") || $0.1.contains("%40")) } && pairs.contains { ["su", "subject", "body"].contains($0.0) })
        if isMail {
            var to = "", cc = "", bcc = "", subj = "", body = ""
            for (k, v) in pairs {
                switch k {
                case "to", "recipients": if to.isEmpty { to = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "cc": if cc.isEmpty { cc = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "bcc": if bcc.isEmpty { bcc = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "su", "subject": if subj.isEmpty { subj = decodeQuery(v, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "body": if body.isEmpty { body = decodeQuery(v, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                default: break
                }
            }
            let p = OutboundPreview(recipients: to, cc: cc, bcc: bcc, subject: subj, body: body, rawDetail: url, kind: "email")
            return p.isEmpty ? nil : p
        }
        if ["x.com", "twitter.com", "threads.net", "threads.com"].contains(host) && basePath.contains("/intent/"),
           let txt = pairs.first(where: { $0.0 == "text" }).map({ decodeQuery($0.1, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }), !txt.isEmpty {
            return OutboundPreview(body: txt, rawDetail: url, kind: "post")
        }
        return nil
    }
    var outboundPreview: OutboundPreview? {
        let raw = (detail ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitHtml = previewHtml.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty || !explicitHtml.isEmpty || (isOutbound && !targetUrl.isEmpty) else { return nil }
        if raw.hasPrefix("{"), let d = raw.data(using: .utf8),
           let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
           (obj["format"] as? String) == "outbound_preview" {
            let g = { (k: String) in (obj[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
            let html = explicitHtml.isEmpty ? g("html") : explicitHtml
            let p = OutboundPreview(
                recipients: g("recipients").isEmpty ? g("to") : g("recipients"),
                cc: g("cc"), bcc: g("bcc"), subject: g("subject"),
                body: g("body").isEmpty ? g("text") : g("body"),
                html: html, rawDetail: g("raw_detail"), kind: g("kind")
            )
            return p.isEmpty ? nil : p
        }
        guard isOutbound else { return nil }
        if explicitHtml.isEmpty, let decoded = Self.decodeComposeURL(raw) ?? (raw.isEmpty ? Self.decodeComposeURL(targetUrl) : nil) {
            return decoded
        }
        if explicitHtml.isEmpty && Self.isLikelyRawJS(raw) {
            let site = Self.friendlyHost(targetUrl)
            let msg = site.isEmpty ? "Sends or publishes live content immediately." : "Sends or publishes live content on \(site)."
            return OutboundPreview(body: msg, rawDetail: raw, kind: "outbound")
        }
        var recipients = "", cc = "", bcc = "", subject = "", bodyLines: [String] = [], rawUrl = ""
        var inBody = false
        for line in raw.components(separatedBy: .newlines) {
            let t = line.trimmingCharacters(in: .whitespaces)
            let low = t.lowercased()
            if low.hasPrefix("page: http://") || low.hasPrefix("page: https://") {
                if let decoded = Self.decodeComposeURL(t) {
                    if recipients.isEmpty { recipients = decoded.recipients }
                    if cc.isEmpty { cc = decoded.cc }
                    if bcc.isEmpty { bcc = decoded.bcc }
                    if subject.isEmpty { subject = decoded.subject }
                    if bodyLines.isEmpty && !decoded.body.isEmpty { bodyLines.append(decoded.body); inBody = true }
                    rawUrl = decoded.rawDetail
                } else { rawUrl = String(t.dropFirst(5)).trimmingCharacters(in: .whitespaces) }
                continue
            }
            if !inBody && (low.hasPrefix("to:") || low.hasPrefix("recipients:") || low.hasPrefix("audience:")) {
                recipients = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces)
            } else if !inBody && low.hasPrefix("cc:") {
                cc = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces)
            } else if !inBody && low.hasPrefix("bcc:") {
                bcc = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces)
            } else if !inBody && low.hasPrefix("subject:") {
                subject = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces)
            } else if !inBody && low.hasPrefix("body:") {
                inBody = true
                let rest = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces)
                if !rest.isEmpty { bodyLines.append(rest) }
            } else {
                bodyLines.append(line)
            }
        }
        let body = bodyLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        let looksHtml = explicitHtml.isEmpty && body.range(of: #"<(?:html|body|div|table|p|h[1-6]|section|article)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
        let html = !explicitHtml.isEmpty ? explicitHtml : (looksHtml ? body : "")
        let p = OutboundPreview(recipients: recipients, cc: cc, bcc: bcc, subject: subject, body: looksHtml ? "" : body, html: html, rawDetail: rawUrl)
        return p.isEmpty ? nil : p
    }
    var technicalDetail: String? {
        let t = outboundPreview?.rawDetail.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return t.isEmpty ? nil : t
    }
    var cleanSummary: String {
        var text = summary.trimmingCharacters(in: .whitespacesAndNewlines)
        for prefix in ["Run on Mac: ", "Run on Windows: ", "Run on VM: "] {
            if text.hasPrefix(prefix) { text = String(text.dropFirst(prefix.count)); break }
        }
        let low = text.lowercased()
        let robotic = low.hasPrefix("send or post on ") || low.hasPrefix("publish or send ") || low.hasPrefix("run javascript") || low.contains(" via page script") || (low.contains(": click \"") && (low.contains("mail.google.com") || low.contains("outlook.") || outboundPreview?.recipients.contains("@") == true))
        if robotic {
            if let p = outboundPreview, !p.recipients.isEmpty {
                let first = p.recipients.split(whereSeparator: { $0 == "," || $0 == ";" }).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                let rec = first.count > 1 ? "\(first[0]) + \(first.count - 1) more" : (first.first ?? p.recipients)
                let su = p.subject.trimmingCharacters(in: .whitespacesAndNewlines)
                return (!su.isEmpty && !su.contains("\n") && su.count <= 56) ? "Send email to \(rec) — \(su)" : "Send email to \(rec)"
            }
            let site = Self.friendlyHost(targetUrl)
            if ["Gmail", "Outlook", "Yahoo Mail", "Proton Mail", "Fastmail"].contains(site) { return "Send email via \(site)" }
            if !site.isEmpty { return low.contains("publish") ? "Publish on \(site)" : "Send on \(site)" }
        }
        return text.isEmpty ? "Approve action" : text
    }
    var contextProjectLabel: String {
        let p = project.trimmingCharacters(in: .whitespacesAndNewlines)
        if !p.isEmpty { return p }
        let f = folder.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        let base = f.split(separator: "/").last.map(String.init) ?? ""
        if !base.isEmpty { return base }
        return targetApp.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    var contextSubjectLabel: String {
        let raw = taskTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidate = raw.isEmpty ? agentName.trimmingCharacters(in: .whitespacesAndNewlines) : raw
        guard !candidate.isEmpty else { return "" }
        if candidate.caseInsensitiveCompare(contextProjectLabel) == .orderedSame || candidate.caseInsensitiveCompare(cleanSummary) == .orderedSame { return "" }
        return candidate
    }
    var cleanPurpose: String {
        let p = purpose.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !p.isEmpty else { return "" }
        if p.caseInsensitiveCompare(cleanSummary) == .orderedSame { return "" }
        let tt = taskTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        if !tt.isEmpty && p.caseInsensitiveCompare(tt) == .orderedSame { return "" }
        return p
    }
    var contextLabel: String {
        let site = Self.friendlyHost(targetUrl)
        let app = targetApp.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = [site, app].filter { !$0.isEmpty && !cleanSummary.localizedCaseInsensitiveContains($0) }
        return parts.joined(separator: " — ")
    }
    var cleanDetail: String? {
        if outboundPreview != nil { return nil }
        let raw = [detail ?? "", targetUrl, targetApp]
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }
        guard let raw, raw.caseInsensitiveCompare(cleanSummary) != .orderedSame else { return nil }
        return raw
    }
}
struct ApprovalPolicyItem: Identifiable, Equatable {
    let id: String; let tool, action, label, detail: String; let configurable, allowed: Bool; let allowId: Int
    init(_ r: [String: Any]) {
        let s = { (k: String) in r[k] as? String ?? "" }
        tool = s("tool"); action = s("action"); label = s("label"); detail = s("detail")
        id = "\(tool):\(action)"
        configurable = (r["configurable"] as? Bool) ?? (((r["configurable"] as? NSNumber)?.intValue ?? 0) != 0)
        allowed = (r["allowed"] as? Bool) ?? (((r["allowed"] as? NSNumber)?.intValue ?? 0) != 0)
        allowId = (r["allow_id"] as? NSNumber)?.intValue ?? 0
    }
}
struct SubagentItem: Identifiable, Equatable {
    let id, kind, name, status, prompt, summary, activity, device, model, effort: String
    let taskId: Int; let updated: Int64; let hasHistory: Bool
    let needsKind: String; let needsIsError: Bool; let why: String; let need: String; let humanRequired: Bool; let hasPendingApproval: Bool
    let targetTaskIds: [Int]
    init(id: String, kind: String, name: String, status: String, prompt: String, summary: String, activity: String, device: String, model: String, effort: String, taskId: Int, updated: Int64, hasHistory: Bool, needsKind: String = "", needsIsError: Bool = false, why: String = "", need: String = "", humanRequired: Bool = false, hasPendingApproval: Bool = false, targetTaskIds: [Int] = []) {
        self.id = id; self.kind = kind; self.name = name; self.status = status; self.prompt = prompt
        self.summary = summary; self.activity = activity; self.device = device; self.model = model
        self.effort = effort; self.taskId = taskId; self.updated = updated; self.hasHistory = hasHistory
        self.needsKind = needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        self.needsIsError = needsIsError; self.why = why; self.need = need; self.humanRequired = humanRequired; self.hasPendingApproval = hasPendingApproval
        self.targetTaskIds = targetTaskIds
    }
    init(_ r: [String: Any]) {
        let s = { (k: String) in r[k] as? String ?? "" }
        taskId = (r["task_id"] as? NSNumber)?.intValue ?? 0
        let rawId = s("id").trimmingCharacters(in: .whitespacesAndNewlines)
        id = !rawId.isEmpty ? rawId : (taskId > 0 ? "task:\(taskId)" : "")
        kind = s("kind"); name = s("name"); status = s("status")
        prompt = s("prompt"); summary = s("summary")
        let act = s("activity").trimmingCharacters(in: .whitespacesAndNewlines)
        let prog = s("progress").trimmingCharacters(in: .whitespacesAndNewlines)
        activity = !act.isEmpty ? act : (!prog.isEmpty ? prog : s("live_line"))
        device = s("device")
        model = s("model"); effort = s("effort")
        updated = (r["updated"] as? NSNumber)?.int64Value ?? (r["updated_at"] as? NSNumber)?.int64Value ?? 0
        hasHistory = (r["has_history"] as? Bool) ?? (kind == "child_task")
        needsKind = s("needs_kind").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        needsIsError = (r["needs_is_error"] as? Bool) ?? ((r["needs_is_error"] as? NSNumber)?.intValue == 1)
        why = s("why"); need = s("need")
        humanRequired = (r["human_required"] as? Bool) ?? ((r["human_required"] as? NSNumber)?.intValue == 1)
        hasPendingApproval = (r["has_pending_approval"] as? Bool) ?? ((r["has_pending_approval"] as? NSNumber)?.intValue == 1)
        var tIds: [Int] = []
        for el in (r["target_task_ids"] as? [Any]) ?? [] {
            let parsed = (el as? Int) ?? (el as? NSNumber)?.intValue ?? (el as? String).flatMap { Int($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
            if let n = parsed, n > 0, !tIds.contains(n) { tIds.append(n) }
        }
        targetTaskIds = tIds
    }
    private var normalizedStatus: String { status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
    var isOwnerWaiting: Bool {
        normalizedStatus == "needs" && (hasPendingApproval || (needsKind == "owner" && !needsIsError) || (needsKind.isEmpty && !needsIsError && humanRequired))
    }
    var isParentWaiting: Bool {
        normalizedStatus == "needs" && needsKind == "parent"
    }
    var isHarnessPaused: Bool {
        normalizedStatus == "needs" && needsKind == "harness"
    }
    var isError: Bool {
        let st = normalizedStatus
        return st == "error" || st == "failed" || (st == "needs" && (needsKind == "error" || (needsKind.isEmpty && needsIsError)))
    }
    var isPausedOrError: Bool {
        isOwnerWaiting || isParentWaiting || isHarnessPaused || isError
    }
    var needsStatusLabel: String {
        if isError && needsKind.isEmpty { return "Stopped with error" }
        return hiveNeedsKindLabel(needsKind, isError: needsIsError)
    }
    var needsSummary: String {
        let parts = [why, need].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        guard let first = parts.first else { return "" }
        if parts.count > 1 && !parts[1].localizedCaseInsensitiveContains(first.prefix(24)) { return "\(first) — \(parts[1])" }
        return first
    }
    var statusSortRank: Int {
        if isOwnerWaiting { return 0 }
        let st = normalizedStatus
        if ["working", "running", "active", "in_progress", "inprogress"].contains(st) { return 1 }
        if isError { return 2 }
        if isParentWaiting || isHarnessPaused || ["needs", "waiting_on", "open", "queued"].contains(st) { return 3 }
        return 4
    }
    var isWorking: Bool { statusSortRank == 1 }
    static func resolveWaiting(id rawId: String, in subs: [SubagentItem]) -> SubagentItem? {
        let clean = rawId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !clean.isEmpty {
            if let exact = subs.first(where: { $0.id == clean }) { return exact }
            if let tid = Int(clean), let hit = subs.first(where: { $0.taskId == tid || $0.id == "task:\(tid)" || $0.id == "task-\(tid)" }) { return hit }
            if (clean.hasPrefix("task:") || clean.hasPrefix("task-")), let tid = Int(clean.dropFirst(5)), let hit = subs.first(where: { $0.taskId == tid }) { return hit }
        }
        return subs.first(where: \.isOwnerWaiting)
    }
    static func sorted(_ items: [SubagentItem]) -> [SubagentItem] {
        items.sorted { $0.statusSortRank != $1.statusSortRank ? $0.statusSortRank < $1.statusSortRank : ($0.updated != $1.updated ? $0.updated > $1.updated : $0.id < $1.id) }
    }
    var liveLine: String {
        let generic: Set<String> = ["", "completed", "inprogress", "in_progress", "running", "working", "done", "pending", "closed"]
        for cand in [activity, summary, prompt] {
            let t = cand.trimmingCharacters(in: .whitespacesAndNewlines)
            if !generic.contains(t.lowercased()) { return t }
        }
        return ""
    }
}
struct DataOrigin: Equatable {
    let taskId: Int; let sessionTitle, source, context: String; let recordedAt: Int64
    static let empty = DataOrigin(taskId: 0, sessionTitle: "", source: "", context: "", recordedAt: 0)
    init(taskId: Int, sessionTitle: String, source: String, context: String, recordedAt: Int64) {
        self.taskId = taskId; self.sessionTitle = sessionTitle; self.source = source; self.context = context; self.recordedAt = recordedAt
    }
    init(_ raw: [String: Any]?) {
        guard let r = raw else { self = .empty; return }
        taskId = (r["task_id"] as? NSNumber)?.intValue ?? 0
        sessionTitle = r["session_title"] as? String ?? ""
        source = r["source"] as? String ?? ""
        context = r["context"] as? String ?? ""
        recordedAt = (r["recorded_at"] as? NSNumber)?.int64Value ?? 0
    }
    var label: String {
        if !sessionTitle.isEmpty && !source.isEmpty && sessionTitle != source { return "\(sessionTitle) (\(source))" }
        return !sessionTitle.isEmpty ? sessionTitle : source
    }
    var isEmpty: Bool { taskId <= 0 && sessionTitle.isEmpty && source.isEmpty && context.isEmpty }
}
struct ObjectItem: Identifiable, Equatable {
    let id: Int; let kind, scope, status, title, summary: String; let hasView: Bool
    let text: String, taskId, requestId: Int, updated: Int64
    let why, action, actionLabel, actionSummary, dataJson: String
    let origin: DataOrigin
    init(_ r: [String: Any]) {
        let data = r["data"] as? [String: Any] ?? [:], num = { (v: Any?) in (v as? NSNumber)?.intValue ?? 0 }, str = { (k: String) in r[k] as? String ?? "" }
        id = num(r["id"]); kind = str("kind"); scope = str("scope"); status = str("status").isEmpty ? "open" : str("status")
        title = str("title"); hasView = (r["has_view"] as? NSNumber)?.boolValue ?? false
        summary = Self.cleanSummary(kind: kind, server: str("summary"), data: data)
        text = data["text"] as? String ?? title; taskId = num(data["task_id"]); requestId = num(data["request_id"])
        updated = (r["updated"] as? NSNumber)?.int64Value ?? (r["updated_at"] as? NSNumber)?.int64Value ?? 0
        why = data["why"] as? String ?? ""; action = data["action"] as? String ?? ""
        actionLabel = str("action_label"); actionSummary = str("action_summary")
        origin = DataOrigin((r["origin"] as? [String: Any]) ?? (data["_origin"] as? [String: Any]))
        dataJson = safeJSONString(data) ?? "{}"
    }
    static func cleanSummary(kind: String, server: String, data: [String: Any]) -> String {
        if kind == "transcript" { return "" }
        if !server.isEmpty { return server }
        return data.sorted { $0.key < $1.key }.compactMap { k, v -> String? in
            if k == "_origin" { return nil }
            if let s = v as? String, !s.isEmpty { return "\(k.replacingOccurrences(of: "_", with: " ")): \(String(s.prefix(100)))" }
            if let n = v as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID() { return "\(k.replacingOccurrences(of: "_", with: " ")): \(n)" }
            if let a = v as? [Any] { return "\(a.count) \(k.replacingOccurrences(of: "_", with: " "))" }
            return nil
        }.prefix(3).joined(separator: ", ")
    }
}
struct RuleCodeRef: Identifiable, Equatable, Hashable {
    let path: String; let line: Int; let kind: String
    var id: String { "\(kind):\(path):\(line)" }
    var label: String { kind == "tag" && line > 0 ? "\(path):\(line)" : path }
}
struct AuditHotspot: Identifiable, Equatable { var id: String { path }; let path: String; let loc: Int }
struct AuditStep: Identifiable, Equatable { let id, title, detail: String; var enabled: Bool }
struct AuditDir: Identifiable, Equatable { var id: String { dir }; let dir: String; let files, loc: Int }
struct CodebaseAuditPlan: Equatable {
    let folder, name: String
    let codeFiles, totalLoc, testFiles, gitCommits, findingsTotal: Int
    let hasPropertyTests: Bool
    let dirs: [AuditDir]
    let hotspots: [AuditHotspot]
    var steps: [AuditStep]
    var payload: [String: Any] {
        ["folder": folder, "name": name, "code_files": codeFiles, "total_loc": totalLoc, "test_files": testFiles,
         "git_commits": gitCommits, "findings_total": findingsTotal, "has_property_tests": hasPropertyTests,
         "dirs": dirs.map { ["dir": $0.dir, "files": $0.files, "loc": $0.loc] },
         "hotspots": hotspots.map { ["path": $0.path, "loc": $0.loc] },
         "steps": steps.map { ["id": $0.id, "title": $0.title, "detail": $0.detail, "enabled": $0.enabled] }]
    }
    static func parse(_ r: [String: Any]) -> CodebaseAuditPlan {
        let num = { (k: String) in (r[k] as? NSNumber)?.intValue ?? 0 }
        let dirs = (r["dirs"] as? [[String: Any]] ?? []).compactMap { d -> AuditDir? in
            let n = d["dir"] as? String ?? ""; return n.isEmpty ? nil : AuditDir(dir: n, files: (d["files"] as? NSNumber)?.intValue ?? 0, loc: (d["loc"] as? NSNumber)?.intValue ?? 0)
        }
        let spots = (r["hotspots"] as? [[String: Any]] ?? []).compactMap { h -> AuditHotspot? in
            let p = h["path"] as? String ?? ""; return p.isEmpty ? nil : AuditHotspot(path: p, loc: (h["loc"] as? NSNumber)?.intValue ?? 0)
        }
        let steps = (r["steps"] as? [[String: Any]] ?? []).map { s in
            AuditStep(id: s["id"] as? String ?? "", title: s["title"] as? String ?? "", detail: s["detail"] as? String ?? "", enabled: (s["enabled"] as? Bool) ?? true)
        }
        return CodebaseAuditPlan(folder: r["folder"] as? String ?? "", name: r["name"] as? String ?? "project",
                                 codeFiles: num("code_files"), totalLoc: num("total_loc"), testFiles: num("test_files"),
                                 gitCommits: num("git_commits"), findingsTotal: num("findings_total"),
                                 hasPropertyTests: (r["has_property_tests"] as? Bool) ?? false, dirs: dirs, hotspots: spots, steps: steps)
    }
}
struct RuleItem: Identifiable, Equatable {
    let id: Int; let text, scope, code: String
    var checkCmd = "", whenJson = ""; var hits = 0, fails = 0, acks = 0, exposures = 0
    var enforcementMode = "active_guidance"; var unusedNoise = false
    var codeRefs: [RuleCodeRef] = []; var overrides = 0; var noisy = false
    var isGuardrail: Bool { enforcementMode == "negative_guardrail" }
    static func parse(_ r: [String: Any]) -> RuleItem {
        let refs: [RuleCodeRef] = (r["code_refs"] as? [[String: Any]] ?? []).compactMap {
            let p = ($0["path"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return p.isEmpty ? nil : RuleCodeRef(path: p, line: ($0["line"] as? NSNumber)?.intValue ?? 0, kind: ($0["kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines))
        }
        let num = { (k: String) in (r[k] as? NSNumber)?.intValue ?? 0 }, str = { (k: String) in r[k] as? String ?? "" }
        let hits = num("hits"), mode = str("enforcement_mode")
        return RuleItem(id: num("id"), text: str("text"), scope: str("scope"), code: str("code"), checkCmd: str("check_cmd"), whenJson: str("when_json"),
                        hits: hits, fails: num("fails"), acks: num("acks"), exposures: max(num("exposures"), hits),
                        enforcementMode: mode.isEmpty ? "active_guidance" : mode, unusedNoise: (r["unused_noise"] as? Bool) ?? (num("unused_noise") != 0),
                        codeRefs: refs, overrides: num("overrides"), noisy: (r["noisy"] as? Bool) ?? (num("noisy") != 0))
    }
    var isExtension: Bool { !code.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var triggers: [String] {
        var out: [String] = []
        let add: (String) -> Void = { s in if !s.isEmpty && !out.contains(s) { out.append(s) } }
        if !checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { add("check script") }
        let raw = whenJson.trimmingCharacters(in: .whitespacesAndNewlines)
        if !raw.isEmpty {
            let before = out.count
            if let data = raw.data(using: .utf8), let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                if (obj["workspace_only"] as? Bool) == true { add("workspace") }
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
struct NodeItem: Identifiable, Equatable {
    let id, name, kind: String; let seen: Int64; var engine = ""; var online: Bool? = nil
    func isOnline(now: Int64) -> Bool { online ?? (now - seen < 90_000) }
}
struct Fact: Identifiable, Equatable {
    let id: Int; var memId = 0; let section, key, value, group: String; let origin: DataOrigin
    var category = ""; var exposures = 0; var acks = 0
    var domain: String {
        if section == "Contacts" { return "contacts" }
        if section == "Playbooks" { return "playbooks" }
        let c = category.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return c.isEmpty ? "general" : c
    }
}
struct AlwaysOnRun: Identifiable, Equatable {
    let id: Int; let title, status, summary: String; let updated: Int64
    init(_ r: [String: Any]) {
        id = (r["id"] as? NSNumber)?.intValue ?? 0
        title = r["title"] as? String ?? "Run"
        status = r["status"] as? String ?? ""
        summary = r["summary"] as? String ?? ""
        updated = (r["updated"] as? NSNumber)?.int64Value ?? (r["updated_at"] as? NSNumber)?.int64Value ?? 0
    }
}
struct AlwaysOnHistoryItem: Identifiable, Equatable {
    var id: String { "\(at)-\(summaryText)" }
    let at: Int64; let summaryText, llmError: String
    init(_ r: [String: Any]) {
        at = (r["at"] as? NSNumber)?.int64Value ?? 0
        summaryText = r["summary_text"] as? String ?? ""
        llmError = r["llm_error"] as? String ?? ""
    }
}
struct AlwaysOnGap: Identifiable, Equatable {
    let id: Int; let scope, summary: String; let updated: Int64
    init(_ r: [String: Any]) {
        id = (r["id"] as? NSNumber)?.intValue ?? 0
        scope = r["scope"] as? String ?? ""
        summary = r["summary"] as? String ?? ""
        updated = (r["updated"] as? NSNumber)?.int64Value ?? (r["updated_at"] as? NSNumber)?.int64Value ?? 0
    }
}
struct AlwaysOnAgent: Identifiable, Equatable {
    let id, name, status, statusLabel, summary: String; let lastRunAt: Int64; let pendingEvents, openDecisions, openGaps, activeTaskId: Int
    let enabled: Bool; let recentRuns: [AlwaysOnRun]; let history: [AlwaysOnHistoryItem]; let gaps: [AlwaysOnGap]
    init(_ r: [String: Any]) {
        id = r["id"] as? String ?? ""; name = r["name"] as? String ?? id; status = r["status"] as? String ?? "watching"
        statusLabel = (r["status_label"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (status == "consolidating" ? "Consolidating…" : status == "indexing" ? "Indexing live" : status == "paused" ? "Paused" : "Watching")
        lastRunAt = (r["last_run_at"] as? NSNumber)?.int64Value ?? 0; pendingEvents = (r["pending_events"] as? NSNumber)?.intValue ?? 0
        openDecisions = (r["open_decisions"] as? NSNumber)?.intValue ?? 0
        openGaps = (r["open_gaps"] as? NSNumber)?.intValue ?? 0; activeTaskId = (r["active_task_id"] as? NSNumber)?.intValue ?? 0
        enabled = (r["enabled"] as? Bool) ?? (status != "paused")
        recentRuns = (r["recent_runs"] as? [[String: Any]] ?? []).map(AlwaysOnRun.init)
        history = (r["history"] as? [[String: Any]] ?? []).map(AlwaysOnHistoryItem.init)
        gaps = (r["gaps"] as? [[String: Any]] ?? []).map(AlwaysOnGap.init)
        if let s = r["summary"] as? String, !s.isEmpty { summary = s }
        else if let m = r["last_summary"] as? [String: Any] {
            let cm = (m["contacts_merged"] as? NSNumber)?.intValue ?? 0, ou = (m["orgs_unified"] as? NSNumber)?.intValue ?? 0, pr = (m["pruned"] as? NSNumber)?.intValue ?? 0
            summary = [cm > 0 ? "\(cm) dupes merged" : "", ou > 0 ? "\(ou) orgs unified" : "", pr > 0 ? "\(pr) pruned" : ""].filter { !$0.isEmpty }.joined(separator: ", ")
        } else { summary = "" }
    }
}
struct KnowledgeHealth: Equatable {
    let indexLifeEnabled: Bool
    static func parse(_ d: [String: Any]) -> KnowledgeHealth {
        KnowledgeHealth(indexLifeEnabled: (d["index_life"] as? [String: Any])?["enabled"] as? Bool ?? false)
    }
}
struct SavedCredential: Identifiable, Equatable {
    let kind, site, username, label, brand, last4: String
    var id: String { kind == "card" ? "card:\(label)" : "login:\(site):\(username)" }
    init(_ r: [String: Any]) {
        kind = r["kind"] as? String ?? "login"; site = r["site"] as? String ?? ""; username = r["username"] as? String ?? ""
        label = r["label"] as? String ?? ""; brand = r["brand"] as? String ?? ""; last4 = r["last4"] as? String ?? ""
    }
}
// An installed app or a Marketplace entry: the server gives both the same shape.
struct AppItem: Identifiable, Equatable {
    var id: String { slug }
    let slug, title, description, kind, previewUrl: String, engines, howToUse: [String], tweakable: Bool, votes: Int
    init(_ r: [String: Any]) {
        slug = r["slug"] as? String ?? ""; title = r["title"] as? String ?? ""; description = r["description"] as? String ?? ""
        kind = r["kind"] as? String ?? "addon"; previewUrl = r["preview_url"] as? String ?? ""
        engines = r["oss_engines"] as? [String] ?? []; howToUse = r["how_to_use"] as? [String] ?? []
        tweakable = r["tweakable"] as? Bool ?? true; votes = (r["votes"] as? NSNumber)?.intValue ?? 0
    }
    var name: String { title.isEmpty ? slug : title }
    var tags: [String] { (kind == "interface" ? ["Interface"] : []) + engines }
}
struct HarnessItem: Identifiable, Equatable { let id, name: String; let installed, mcp, hooks: Bool }
enum Page { case chat, agents, rules, knowledge, apps, devices, accounts }
struct BoardSession: Identifiable {
    let tasks: [TaskItem]
    let focus: TaskItem
    var id: String { focus.groupKey }
    var title: String { focus.displayTitle }
    var pinned: Bool { tasks.contains { $0.pinned } }
    static func visiblePanelTasks(in tasks: [TaskItem]) -> [TaskItem] {
        let hasChecklist = tasks.contains { $0.mode == "checklist" }
        return hasChecklist ? tasks.filter { $0.mode == "checklist" || $0.mode == "external" } : tasks
    }
    var visibleTasks: [TaskItem] { Self.visiblePanelTasks(in: tasks) }
    @MainActor var unreadCount: Int { visibleTasks.filter(IdeStore.isPanelTaskUnread).count }
    @MainActor var hasUnread: Bool {
        unreadCount > 0 || (IdeStore.pending.contains(focus.status) && !AgentsPage.isScheduled(focus) && !AgentsPage.isSessionReviewed(focus))
    }
    init(_ group: [TaskItem]) {
        tasks = group
        let primary = group.filter { $0.mode != "checklist" }
        let pool = primary.isEmpty ? group : primary
        focus = pool.first { $0.status == "needs" } ?? pool.first { $0.status == "working" }
            ?? pool.first { IdeStore.pending.contains($0.status) } ?? pool[0]
    }
    static func grouped(_ tasks: [TaskItem]) -> [BoardSession] {
        let nonDrop = tasks.filter { $0.status != "dropped" }
        let newest = nonDrop.filter { !$0.isSubagentTask }
            .sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        return Dictionary(grouping: newest, by: \.groupKey).values.map(BoardSession.init).sorted {
            ($0.tasks[0].updated, $0.tasks[0].id) > ($1.tasks[0].updated, $1.tasks[0].id)
        }
    }
}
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
struct QuickTask: Identifiable { let id: Int; let title, status: String }
extension IdeStore {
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
}

extension ChatEntry {
    nonisolated private static func shortTail(_ path: String) -> String {
        let segs = path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init)
        return segs.count >= 2 ? "\(segs[segs.count - 2])/\(segs[segs.count - 1])" : (segs.last ?? path)
    }

    nonisolated static func synthesizeUnifiedDiff(path: String, args: [String: Any]) -> String {
        if let raw = (args["diff"] as? String ?? args["patch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty { return raw }
        let hdr = path.isEmpty ? "file" : path
        func hunks(old: String, neu: String) -> [String] {
            var out: [String] = []
            let oldLines = old.isEmpty ? [] : old.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
            let newLines = neu.isEmpty ? [] : neu.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
            guard !oldLines.isEmpty || !newLines.isEmpty else { return [] }
            out.append("@@ -1,\(oldLines.count) +1,\(newLines.count) @@")
            out.append(contentsOf: oldLines.map { "-\($0)" }); out.append(contentsOf: newLines.map { "+\($0)" })
            return out
        }
        var body: [String] = []
        if let edits = (args["Edits"] ?? args["edits"]) as? [[String: Any]] {
            for e in edits {
                let o = (e["Target"] as? String ?? e["old_string"] as? String ?? ""), n = (e["Replacement"] as? String ?? e["new_string"] as? String ?? "")
                body.append(contentsOf: hunks(old: o, neu: n))
            }
        } else {
            let o = (args["Target"] as? String ?? args["old_string"] as? String ?? args["TargetContent"] as? String ?? "")
            let n = (args["Replacement"] as? String ?? args["new_string"] as? String ?? args["ReplacementContent"] as? String ?? args["Content"] as? String ?? args["content"] as? String ?? "")
            body.append(contentsOf: hunks(old: o, neu: n))
        }
        return body.isEmpty ? "" : (["--- a/\(hdr)", "+++ b/\(hdr)"] + body).joined(separator: "\n")
    }

    nonisolated static func diffCounts(fromDiff diff: String) -> (Int, Int) {
        var a = 0, r = 0
        for line in diff.components(separatedBy: "\n") {
            if line.hasPrefix("+") && !line.hasPrefix("+++") { a += 1 }
            else if line.hasPrefix("-") && !line.hasPrefix("---") { r += 1 }
        }
        return (a, r)
    }

    nonisolated private static func countDiffLines(_ args: [String: Any]) -> (Int, Int) {
        let countLines: (Any?) -> Int = { raw in
            guard let s = raw as? String, !s.isEmpty else { return 0 }
            return s.components(separatedBy: "\n").count
        }
        if let a = (args["added"] as? NSNumber)?.intValue, let r = (args["removed"] as? NSNumber)?.intValue, (a > 0 || r > 0) {
            return (a, r)
        }
        if let edits = (args["Edits"] ?? args["edits"]) as? [[String: Any]] {
            return edits.reduce((0, 0)) { acc, e in
                let old = max(countLines(e["Target"]), countLines(e["old_string"]))
                let neu = max(countLines(e["Replacement"]), countLines(e["new_string"]))
                return (acc.0 + neu, acc.1 + old)
            }
        }
        let old = max(countLines(args["Target"]), max(countLines(args["old_string"]), countLines(args["TargetContent"])))
        let neu = max(countLines(args["Replacement"]), max(countLines(args["new_string"]), max(countLines(args["ReplacementContent"]), max(countLines(args["Content"]), countLines(args["content"])))))
        return (neu, old)
    }

    nonisolated private static func cleanArgLines(_ args: [String: Any], omit: Set<String> = []) -> String {
        args.keys.sorted().compactMap { k -> String? in
            if omit.contains(k) || k.hasPrefix("_") { return nil }
            guard let val = args[k], !(val is NSNull) else { return nil }
            let rendered: String
            if let s = val as? String { rendered = s.trimmingCharacters(in: .whitespacesAndNewlines) }
            else if let n = val as? NSNumber { rendered = CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "true" : "false") : n.stringValue }
            else if let j = safeJSONString(val, options: [.sortedKeys]) { rendered = j }
            else { rendered = "\(val)" }
            return (rendered.isEmpty || rendered == "{}" || rendered == "[]") ? nil : "\(k): \(rendered.prefix(4000))"
        }.joined(separator: "\n")
    }

    nonisolated static func fromStepRow(id: Int, who: String, text: String) -> (entry: ChatEntry, key: String?)? {
        let str = { (d: [String: Any], keys: [String]) -> String in
            for k in keys { if let v = d[k] as? String, !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return v.trimmingCharacters(in: .whitespacesAndNewlines) } }
            return ""
        }
        if who == "files" {
            if text.hasPrefix("{"), let v = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] {
                if let changes = v["changes"] as? [[String: Any]], !changes.isEmpty {
                    let labels = changes.prefix(4).compactMap { ch -> String? in
                        guard let p = ch["path"] as? String, !p.isEmpty else { return nil }
                        let verb = switch (ch["kind"] as? String ?? "").lowercased() {
                        case "add", "create", "created": "Created"
                        case "delete", "remove", "deleted": "Deleted"
                        case "move", "rename", "renamed": "Moved"
                        default: "Edited"
                        }
                        return "\(verb) \(shortTail(p))"
                    }
                    let paths = changes.compactMap { $0["path"] as? String }.filter { !$0.isEmpty }
                    let more = changes.count > 4 ? " (+\(changes.count - 4) more)" : ""
                    let add = changes.reduce(0) { $0 + (($1["added"] as? NSNumber)?.intValue ?? 0) }
                    let rem = changes.reduce(0) { $0 + (($1["removed"] as? NSNumber)?.intValue ?? 0) }
                    let diff = changes.compactMap { $0["diff"] as? String }.filter { !$0.isEmpty }.joined(separator: "\n")
                    let dc = (add == 0 && rem == 0 && !diff.isEmpty) ? diffCounts(fromDiff: diff) : (add, rem)
                    return (ChatEntry(id: id, who: "tool", text: labels.joined(separator: ", ") + more, detail: paths.joined(separator: "\n"), stepKind: "edit", stepInput: paths.joined(separator: "\n"), stepAdded: dc.0, stepRemoved: dc.1, stepDiff: diff), v["id"].map { "\($0)" })
                }
                let p = str(v, ["path", "file_path", "Path"])
                if !p.isEmpty {
                    let kind = str(v, ["kind"]).lowercased()
                    let verb = (kind == "create" || kind == "add") ? "Created" : "Edited"
                    let diff = str(v, ["diff", "patch"])
                    var (add, rem) = countDiffLines(v)
                    if add == 0 && rem == 0 && !diff.isEmpty { (add, rem) = diffCounts(fromDiff: diff) }
                    let fOut = String(str(v, ["output"]).prefix(12000))
                    return (ChatEntry(id: id, who: "tool", text: "\(verb) \(shortTail(p))", detail: [p, fOut].filter { !$0.isEmpty }.joined(separator: "\n"), stepKind: "edit", stepInput: p, stepOutput: fOut, stepAdded: add, stepRemoved: rem, stepDiff: diff), nil)
                }
            }
            let first = String(text.split(separator: "\n").first ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if first.isEmpty { return nil }
            let lbl = (first.hasPrefix("/") || first.hasPrefix("~")) ? "Edited \(shortTail(first))" : String(first.prefix(130))
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: first, stepKind: "edit", stepInput: first), nil)
        }
        if who == "subagent" {
            let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
            let name = str(v, ["name"]).isEmpty ? "Subagent" : str(v, ["name"])
            let st = str(v, ["status"])
            let inp = str(v, ["prompt"])
            let out = str(v, ["summary"])
            let det = [inp, out].filter { !$0.isEmpty }.joined(separator: "\n\n")
            return (ChatEntry(id: id, who: "tool", text: "Subagent: \(name)", detail: det, stepKind: "subagent", stepBadge: st, stepInput: inp, stepOutput: out), v["id"].map { "\($0)" })
        }
        if who == "command" {
            let lines = text.components(separatedBy: "\n")
            let first = String((lines.first ?? "").trimmingCharacters(in: .whitespacesAndNewlines).prefix(130))
            let out = lines.dropFirst().joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            return (ChatEntry(id: id, who: "tool", text: first, detail: String(out.prefix(12000)), stepKind: "cmd", stepOutput: String(out.prefix(12000))), nil)
        }
        let v = (try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]) ?? [:]
        if v.isEmpty {
            let first = String(text.split(separator: "\n").first ?? "").prefix(130)
            return (ChatEntry(id: id, who: "tool", text: String(first), stepKind: "tool"), nil)
        }
        let name = str(v, ["tool", "command", "type"])
        let low = name.lowercased()
        let args = (v["arguments"] as? [String: Any]) ?? [:]
        let status = str(v, ["status"])
        let badge = status == "failed" ? "failed" : status == "inProgress" ? "running" : ""
        let outText = String(str(v, ["output"]).prefix(12000))
        let key = v["id"].map { "\($0)" }
        if ["edit_file", "write_file", "write_to_file", "replace_file_content", "multi_replace_file_content", "edit", "write"].contains(low) {
            let p = str(args, ["Path", "path", "file_path", "TargetFile"])
            let diff = synthesizeUnifiedDiff(path: p, args: v["diff"] != nil ? v : args)
            var (add, rem) = countDiffLines(v["added"] != nil ? v : args)
            if add == 0 && rem == 0 && !diff.isEmpty { (add, rem) = diffCounts(fromDiff: diff) }
            let verb = low.hasPrefix("write") ? "Wrote" : "Edited"
            let lbl = p.isEmpty ? "\(verb) file" : "\(verb) \(shortTail(p))"
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [p, outText].filter { !$0.isEmpty }.joined(separator: "\n"), stepKind: "edit", stepBadge: badge, stepInput: p, stepOutput: outText, stepAdded: add, stepRemoved: rem, stepDiff: diff), key)
        }
        if ["read_file", "view_file", "read", "grep_search", "grep", "find_by_name", "glob", "list_dir", "search_web"].contains(low) {
            let target = str(args, ["Path", "path", "target", "query", "Query", "Pattern", "pattern", "SearchPath"])
            let sl = (args["StartLine"] ?? args["start_line"]) as? Int
            let el = (args["EndLine"] ?? args["end_line"]) as? Int
            let range = (sl != nil && el != nil) ? " (L\(sl!)–\(el!))" : ""
            let lbl = low == "search_web" ? "Web search: \(target.prefix(70))" : (low.contains("grep") ? "Searched \(target.prefix(70))" : (target.isEmpty ? "Read file" : "Read \(shortTail(target))\(range)"))
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [target, outText].filter { !$0.isEmpty }.joined(separator: "\n"), stepKind: "read", stepBadge: badge, stepInput: target, stepOutput: outText), key)
        }
        if ["manage_worker", "handoff", "send_message", "delegate", "message_task", "sessions"].contains(low) {
            let act = str(args, ["action"]).lowercased()
            let tid = (args["task"] as? NSNumber)?.intValue ?? 0
            let recip = str(args, ["Recipient", "recipient", "title"])
            let sent = str(args, ["message", "Message", "text", "prompt", "request", "Prompt"])
            let targetLbl = !recip.isEmpty ? String(recip.prefix(40)) : (tid > 0 ? "worker" : "agent")
            let verb = act == "check_in" ? "Checked in on" : (low == "handoff" ? "Handed off to" : (act == "list" ? "Listed" : "Messaged"))
            let lbl = act == "list" ? "Listed live sessions" : "\(verb) \(targetLbl)"
            let inp = !sent.isEmpty ? sent : cleanArgLines(args)
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [inp, outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "agent", stepBadge: badge, stepInput: String(inp.prefix(700)), stepOutput: outText), key)
        }
        if ["spawn_subagent", "invoke_subagent"].contains(low) {
            let title = str(args, ["title", "Role", "role", "TypeName"])
            let prompt = str(args, ["prompt", "Prompt"])
            return (ChatEntry(id: id, who: "tool", text: title.isEmpty ? "Launched subagent" : "Launched subagent: \(title.prefix(64))", detail: [prompt, outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "subagent", stepBadge: badge, stepInput: String(prompt.prefix(700)), stepOutput: outText), key)
        }
        if ["add_tasks", "end_tasks", "schedule_task"].contains(low) {
            let batch = args["tasks"] as? [[String: Any]] ?? []
            let titles = batch.compactMap { $0["title"] as? String }.filter { !$0.isEmpty }
            let single = str(args, ["title", "outcome"])
            let lbl: String
            if low == "add_tasks" {
                lbl = !titles.isEmpty ? "Created \(titles.count) task\(titles.count == 1 ? "" : "s")" : (!single.isEmpty ? "Created task: \(single.prefix(64))" : "Created task")
            } else if low == "end_tasks" {
                let n = batch.count
                lbl = n > 1 ? "Completed \(n) tasks" : (args["done"] as? Bool == false ? "Paused task for input" : "Completed task")
            } else {
                lbl = !single.isEmpty ? "Scheduled: \(single.prefix(64))" : "Scheduled task"
            }
            let inp = !titles.isEmpty ? titles.map { "• \($0)" }.joined(separator: "\n") : (!single.isEmpty ? single : cleanArgLines(args))
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [inp, outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "task", stepBadge: badge, stepInput: String(inp.prefix(700)), stepOutput: outText), key)
        }
        if ["run_command", "mac_shell", "vm_shell", "windows_shell", "bash"].contains(low) {
            let cmd = str(args, ["command", "CommandLine", "toolSummary"])
            let lbl = cmd.isEmpty ? name : "$ \(cmd.split(separator: "\n").first.map(String.init)?.prefix(110) ?? "")"
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: outText, stepKind: "cmd", stepBadge: badge, stepInput: String(cmd.prefix(4000)), stepOutput: outText), key)
        }
        if low.hasPrefix("browser_") {
            let u = str(args, ["url", "text"])
            let verb = name.replacingOccurrences(of: "browser_", with: "").replacingOccurrences(of: "_", with: " ").capitalized
            let lbl = u.isEmpty ? "Browser: \(verb)" : "Browser \(verb): \(u.prefix(64))"
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [cleanArgLines(args), outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "browser", stepBadge: badge, stepInput: cleanArgLines(args), stepOutput: outText), key)
        }
        if ["rule", "add_rule", "memory", "objects", "ui", "report_progress"].contains(low) {
            let act = str(args, ["action", "phase"])
            let what = str(args, ["text", "title", "summary", "query", "key"])
            let nice = low == "report_progress" ? "Progress" : (low == "ui" ? "Workspace" : name.replacingOccurrences(of: "_", with: " ").capitalized)
            let lbl = [nice, act, String(what.prefix(64))].filter { !$0.isEmpty }.joined(separator: " ")
            let inp = cleanArgLines(args, omit: ["html"])
            return (ChatEntry(id: id, who: "tool", text: lbl, detail: [inp, outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "tool", stepBadge: badge, stepInput: String(inp.prefix(500)), stepOutput: outText), key)
        }
        let inp = cleanArgLines(args)
        let firstVal = args.keys.sorted().first.flatMap { args[$0] }.map { "\($0)".replacingOccurrences(of: "\n", with: " ").prefix(48) }
        let lbl = firstVal.map { "\(name): \($0)" } ?? (name.isEmpty ? "Step" : name)
        return (ChatEntry(id: id, who: "tool", text: String(lbl.prefix(120)), detail: [inp, outText].filter { !$0.isEmpty }.joined(separator: "\n\n"), stepKind: "tool", stepBadge: badge, stepInput: String(inp.prefix(500)), stepOutput: outText), key)
    }

    /// Merge Hive-originated server `owner` (e.g. clarification selections & Hive replies) and `hive` delivery notices
    /// into local harness transcripts (`antigravity:`, `claude:`, `codex:`) without colliding IDs or duplicating turns.
    nonisolated static func mergeLocalAndServerLogs(local: [[String: Any]], server: [[String: Any]]) -> [[String: Any]] {
        guard !server.isEmpty else { return local }
        if local.isEmpty { return server }
        let norm: (String) -> String = { $0.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        let localOwners = local.compactMap { r -> String? in
            guard (r["who"] as? String) == "owner", let t = r["text"] as? String else { return nil }
            let n = norm(t); return n.isEmpty ? nil : n
        }
        let localMaxAt = local.compactMap { ($0["at"] as? NSNumber)?.int64Value }.max() ?? 0
        let stepOrAfterWho: Set<String> = ["tool-item", "tool", "command", "files", "subagent", "progress", "gate", "agent", "done", "needs you", "influence", "image"]
        var out = local
        var seenOverlay = Set<String>()
        for r in server {
            let who = (r["who"] as? String) ?? ""
            let rowAt = (r["at"] as? NSNumber)?.int64Value ?? 0
            let allowNewStep = stepOrAfterWho.contains(who) && (localMaxAt == 0 || rowAt > localMaxAt)
            guard who == "owner" || who == "hive" || allowNewStep else { continue }
            let rawText = (r["text"] as? String) ?? "", n = norm(rawText)
            guard !n.isEmpty else { continue }
            if who == "owner", localOwners.contains(where: { $0 == n || (n.count >= 24 && $0.contains(n)) || ($0.count >= 24 && n.contains($0)) }) { continue }
            let key = "\(who):\(rowAt):\(n.prefix(160))"
            if !seenOverlay.insert(key).inserted { continue }
            var copy = r
            let sid = (r["id"] as? NSNumber)?.intValue ?? out.count
            copy["id"] = 1_000_000_000 + abs(sid)
            out.append(copy)
        }
        return out
    }
}

struct TaskRecalledItem: Identifiable, Equatable {
    let kind: String
    let itemId: Int
    let title: String
    let detail: String
    let quote: String
    let defaultAction: String
    let changedTo: String
    let createdAt: Int64
    let source: String
    var id: String { "\(kind):\(itemId):\(title)" }
}

struct TaskLogStep: Identifiable, Equatable {
    let id: Int; let at: Int64; let who, text, filePath, diff: String; let added, removed: Int
    var subagentName: String = ""
    var source: String = ""
    init(id: Int, at: Int64, who: String, text: String, subagentName: String = "", source: String = "", filePath: String = "", diff: String = "", added: Int = 0, removed: Int = 0) {
        self.id = id; self.at = at; self.who = who; self.text = text; self.subagentName = subagentName; self.source = source; self.filePath = filePath; self.diff = diff; self.added = added; self.removed = removed
    }
}

struct TaskThreadItem: Identifiable, Equatable {
    let id: Int
    let title: String
    let status: String
    let updated: Int64
    let outcome: String
}

struct TaskOutcomeRevision: Identifiable, Equatable {
    let id, rev: Int; let at: Int64; let status, why, need, outcome, outcomeHtml, outcomeDiff: String; let isCurrent: Bool
    static func parseList(_ raw: Any?) -> [TaskOutcomeRevision] {
        (raw as? [[String: Any]] ?? []).enumerated().map { idx, m in
            let rid = (m["id"] as? NSNumber)?.intValue ?? 0
            return TaskOutcomeRevision(
                id: rid, rev: (m["rev"] as? NSNumber)?.intValue ?? (idx + 1), at: (m["at"] as? NSNumber)?.int64Value ?? 0,
                status: m["status"] as? String ?? "", why: m["why"] as? String ?? "", need: m["need"] as? String ?? "",
                outcome: m["outcome"] as? String ?? "", outcomeHtml: m["outcome_html"] as? String ?? "", outcomeDiff: m["outcome_diff"] as? String ?? "",
                isCurrent: (m["is_current"] as? Bool) ?? (rid == 0)
            )
        }
    }
}

struct TaskOutcomeDetail: Equatable {
    let id: Int
    let title: String
    let status: String
    let quote: String
    let outcome: String
    let outcomeHtml: String
    let outcomeDiff: String
    let why: String
    let need: String
    let updated: Int64
    let reviewedAt: Int64
    var dependsOn: [Int] = []
    var dependsOnTitles: [String] = []
    var followsUpId: Int = 0
    var threadRootId: Int = 0
    var threadChain: [TaskThreadItem] = []
    var followUps: [TaskThreadItem] = []
    var controls: [TaskSettingControl] = []
    var recalled: [TaskRecalledItem] = []
    var steps: [TaskLogStep] = []
    var outcomeHistory: [TaskOutcomeRevision] = []
    var activeSubagent: SubagentItem? = nil
    var activeMs: Int64 = 0
    var timingPaused: Bool = false
}

enum SettingsOverlay: String, Identifiable, Equatable {
    case rules, brief, playbooks, diagnostics, autopilot
    var id: String { rawValue }
    var title: String {
        switch self {
        case .rules: return "Agent Rules"
        case .brief: return "Context Summary"
        case .playbooks: return "Site Playbooks"
        case .diagnostics: return "Archived & Tool Telemetry"
        case .autopilot: return "Autopilot & Device Management"
        }
    }
}

struct ReplyTargetChip: Identifiable, Equatable { let id: Int; let title: String }

struct QueuedMessageItem: Identifiable, Equatable {
    let id: Int
    let at: Int64
    let text: String
    let followsUpTaskId: Int
    init(_ r: [String: Any]) {
        id = (r["id"] as? NSNumber)?.intValue ?? 0
        at = (r["at"] as? NSNumber)?.int64Value ?? 0
        text = r["text"] as? String ?? ""
        followsUpTaskId = (r["follows_up_task_id"] as? NSNumber)?.intValue ?? 0
    }
}

struct TtsStatusInfo: Equatable {
    var vmInstalled = false
    var localInstalled = false
    var runOn = "auto"
    var sizeMb = 310
    var model = "kokoro-en-v0_19"
    var anyReady: Bool { localInstalled || vmInstalled }
}

struct PendingTtsDownload: Equatable {
    let text: String
    let label: String
    let sizeMb: Int
}

struct SpecialistItem: Identifiable, Equatable {
    let id: Int; let domain, title, description, status, prompt: String
    let taskId, agentId, useCount: Int; let lastUsedAt: Int64; let projects: [String]
    var itemKey: String { id > 0 ? "obj:\(id)" : "dom:\(domain):\(taskId)" }
    init(_ r: [String: Any]) {
        id = (r["id"] as? NSNumber)?.intValue ?? 0; domain = r["domain"] as? String ?? ""; title = r["title"] as? String ?? ""
        description = r["description"] as? String ?? ""; status = r["status"] as? String ?? "dormant"; prompt = r["prompt"] as? String ?? ""
        taskId = (r["task_id"] as? NSNumber)?.intValue ?? 0; agentId = (r["agent_id"] as? NSNumber)?.intValue ?? 0
        useCount = (r["use_count"] as? NSNumber)?.intValue ?? 0; lastUsedAt = (r["last_used_at"] as? NSNumber)?.int64Value ?? 0
        projects = (r["projects"] as? [String]) ?? []
    }
}
