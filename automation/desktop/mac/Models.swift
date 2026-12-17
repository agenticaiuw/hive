import Foundation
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
struct ClarifyOption: Identifiable, Equatable { var id: Int { index }; let index: Int; let label, detail: String; let recommended: Bool }
struct TaskItem: Identifiable, Equatable {
    let id: Int; let title: String; var status: String; let project: String; var need: String; var updated: Int64
    var sessionTitle = ""
    var why = "", quote = "", outcome = "", progress = "", lastLog = "", lastLogWho = "", mode = "", device = ""
    var displayTitle: String { sessionTitle.isEmpty ? title : sessionTitle }
    var hasView = false, viewRev: Int64 = 0, parentTaskId = 0
    var agentId = 0, agentRole = "", agentKind = "", agentName = "", provider = "", agentModel = "", agentEffort = ""
    var toolCalls = 0, toolErrors = 0, tokens = 0
    var checksPassed = 0, checksFailed = 0, diffStat = "", contextInjectTrigger = "", contextInjectNote = "", contextInjectRules: [Int] = [], contextInjectCount = 0
    var clarifyOptions: [ClarifyOption] = []
    var needsIsError: Bool? = nil
    var effectiveNeedsIsError: Bool {
        if let v = needsIsError { return v }
        if status == "queued" && !why.isEmpty { return true }
        let low = "\(why) \(need)".lowercased()
        return ["turn failed", "invalid model", "quota", "usage limit", "rate_limit", "429", "401", "unauthenticated", "sign in to this provider", "safety filter", "exited 3 times", "stopped 3 times", "reply to retry, switch model/provider", "conflicts with --effort"].contains { low.contains($0) }
    }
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
        if tokens > 0 {
            parts.append(Self.formatTokens(tokens))
            let exact = NumberFormatter.localizedString(from: NSNumber(value: tokens), number: .decimal)
            help.append("Tokens: \(exact)")
        }
        let trig = hiveTriggerLabel(contextInjectTrigger)
        let note = contextInjectNote.trimmingCharacters(in: .whitespacesAndNewlines)
        let ciCount = max(contextInjectRules.count, contextInjectCount)
        if !contextInjectRules.isEmpty {
            let preview = contextInjectRules.prefix(3).map { "R\($0)" }.joined(separator: ", ")
            let more = contextInjectRules.count > 3 ? ", +\(contextInjectRules.count - 3)" : ""
            parts.append("\(ciCount) rule\(ciCount == 1 ? "" : "s") (\(preview)\(more))")
            let ids = contextInjectRules.map { "R\($0)" }.joined(separator: ", ")
            help.append("Injected rules: \(ids)" + (trig.isEmpty ? "" : " (\(trig))"))
        } else if ciCount > 0 {
            parts.append("\(ciCount) rule\(ciCount == 1 ? "" : "s") injected" + (trig.isEmpty ? "" : " (\(trig))"))
            help.append("Injected rules: \(ciCount)" + (trig.isEmpty ? "" : " (\(trig))"))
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
    static let askFirstActions: Set<String> = ["payment_card", "destructive_shell", "git_push", "install_addon"]
    let id: String; let taskId: Int; let tool, action, summary, targetApp, targetUrl, status: String
    let taskTitle: String, detail: String?; let canAlwaysAllow: Bool
    init(id: String, taskId: Int, tool: String, action: String, summary: String, targetApp: String, targetUrl: String, status: String, taskTitle: String, detail: String?, canAlwaysAllow: Bool? = nil) {
        self.id = id; self.taskId = taskId; self.tool = tool; self.action = action; self.summary = summary
        self.targetApp = targetApp; self.targetUrl = targetUrl; self.status = status; self.taskTitle = taskTitle; self.detail = detail
        self.canAlwaysAllow = canAlwaysAllow ?? !Self.askFirstActions.contains(action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }
    var rescue: Bool { tool == "human_rescue" }
}
struct SubagentItem: Identifiable, Equatable {
    let id, kind, name, status, prompt, summary, activity, device, model, effort: String
    let taskId: Int; let updated: Int64; let hasHistory: Bool
    init(_ r: [String: Any]) {
        let s = { (k: String) in r[k] as? String ?? "" }
        id = s("id"); kind = s("kind"); name = s("name"); status = s("status")
        prompt = s("prompt"); summary = s("summary"); activity = s("activity"); device = s("device")
        model = s("model"); effort = s("effort")
        taskId = (r["task_id"] as? NSNumber)?.intValue ?? 0
        updated = (r["updated"] as? NSNumber)?.int64Value ?? 0
        hasHistory = (r["has_history"] as? Bool) ?? (kind == "child_task")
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
        if !sessionTitle.isEmpty && !source.isEmpty && sessionTitle != source { return "\(sessionTitle) · \(source)" }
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
        updated = (r["updated"] as? NSNumber)?.int64Value ?? 0
        why = data["why"] as? String ?? ""; action = data["action"] as? String ?? ""
        actionLabel = str("action_label"); actionSummary = str("action_summary")
        origin = DataOrigin((r["origin"] as? [String: Any]) ?? (data["_origin"] as? [String: Any]))
        dataJson = (try? JSONSerialization.data(withJSONObject: data)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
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
        }.prefix(3).joined(separator: " · ")
    }
    init(localNote id: Int, text: String, scope: String = "", status: String = "open", updated: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        self.id = id; kind = "note"; self.scope = scope; self.status = status
        title = String((text.split(separator: "\n", omittingEmptySubsequences: true).first ?? "").prefix(240))
        summary = ""; hasView = false; self.text = text; taskId = 0; requestId = 0; self.updated = updated
        why = ""; action = ""; actionLabel = ""; actionSummary = ""; origin = .empty; dataJson = "{}"
    }
    var dataDict: [String: Any] { (try? JSONSerialization.jsonObject(with: Data(dataJson.utf8)) as? [String: Any]) ?? [:] }
}
struct ObjectKindCount: Identifiable, Equatable { var id: String { kind }; let kind: String; let count: Int }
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
struct Fact: Identifiable, Equatable {
    let id: Int; var memId = 0; let section, key, value, group: String; let origin: DataOrigin
    var category = ""; var exposures = 0; var acks = 0
    static let categories: Set<String> = ["operating_style", "commitments", "environment", "people_orgs", "biography", "habits_prefs"]
    var domain: String {
        if section == "Contacts" { return "contacts" }
        if section == "Playbooks" { return "playbooks" }
        let c = category.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return Self.categories.contains(c) ? c : "habits_prefs"
    }
}
struct UsageEvent: Identifiable, Equatable {
    let id: String; let at: Int64; let taskId: Int; let sessionTitle, project, trigger, kind, note, defaultAction, changedTo: String
    static func parse(_ r: [String: Any], idx: Int) -> UsageEvent {
        let at = (r["at"] as? NSNumber)?.int64Value ?? 0, tid = (r["task_id"] as? NSNumber)?.intValue ?? 0
        return UsageEvent(id: "\(at)-\(tid)-\(idx)", at: at, taskId: tid, sessionTitle: r["session_title"] as? String ?? "", project: r["project"] as? String ?? "", trigger: r["trigger"] as? String ?? "", kind: r["kind"] as? String ?? "shown", note: r["note"] as? String ?? "", defaultAction: r["default_action"] as? String ?? "", changedTo: r["changed_to"] as? String ?? "")
    }
}
struct ManagerDecision: Identifiable, Equatable { let id: Int; let title, scope, summary, recommendation: String; let urgent: Bool }
struct AlwaysOnAgent: Identifiable, Equatable {
    let id, name, status, statusLabel, summary: String; let lastRunAt: Int64; let pendingEvents, openGaps, activeTaskId: Int
    init(_ r: [String: Any]) {
        id = r["id"] as? String ?? ""; name = r["name"] as? String ?? id; status = r["status"] as? String ?? "watching"
        statusLabel = (r["status_label"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (status == "consolidating" ? "Consolidating…" : status == "indexing" ? "Indexing live" : status == "paused" ? "Paused" : "Live · Watching")
        lastRunAt = (r["last_run_at"] as? NSNumber)?.int64Value ?? 0; pendingEvents = (r["pending_events"] as? NSNumber)?.intValue ?? 0
        openGaps = (r["open_gaps"] as? NSNumber)?.intValue ?? 0; activeTaskId = (r["active_task_id"] as? NSNumber)?.intValue ?? 0
        if let s = r["summary"] as? String, !s.isEmpty { summary = s }
        else if let m = r["last_summary"] as? [String: Any] {
            let cm = (m["contacts_merged"] as? NSNumber)?.intValue ?? 0, ou = (m["orgs_unified"] as? NSNumber)?.intValue ?? 0, pr = (m["pruned"] as? NSNumber)?.intValue ?? 0
            summary = [cm > 0 ? "\(cm) dupes merged" : "", ou > 0 ? "\(ou) orgs unified" : "", pr > 0 ? "\(pr) pruned" : ""].filter { !$0.isEmpty }.joined(separator: " · ")
        } else { summary = "" }
    }
}
struct ArchivedItem: Identifiable, Equatable { var id: String { "\(kind):\(itemId)" }; let kind: String; let itemId: Int; let title: String }
struct ResearchBackingItem: Identifiable, Equatable { var id: String { area }; let area, summary: String; let sources: [String] }
struct KnowledgeHealth: Equatable {
    let activeRules, archivedRules, activeMemories, archivedMemories: Int
    let indexLifeEnabled: Bool
    let decisions: [ManagerDecision]; let archived: [ArchivedItem]; let research: [ResearchBackingItem]
    static func parse(_ d: [String: Any]) -> KnowledgeHealth {
        let rr = d["rules"] as? [String: Any] ?? [:], mm = d["memories"] as? [String: Any] ?? [:], arch = d["archived"] as? [String: Any] ?? [:]
        let num = { (o: [String: Any], k: String) in (o[k] as? NSNumber)?.intValue ?? 0 }
        let decs = (d["open_decisions"] as? [[String: Any]] ?? []).compactMap { o -> ManagerDecision? in
            let id = num(o, "id"); guard id > 0 else { return nil }; let dat = o["data"] as? [String: Any] ?? [:]
            return ManagerDecision(id: id, title: o["title"] as? String ?? "", scope: o["scope"] as? String ?? "", summary: dat["summary"] as? String ?? "", recommendation: dat["recommendation"] as? String ?? "", urgent: (dat["urgent"] as? Bool) ?? false)
        }
        var items: [ArchivedItem] = []
        for r in (arch["rules"] as? [[String: Any]] ?? []).prefix(12) { let id = num(r, "id"); if id > 0 { items.append(ArchivedItem(kind: "rule", itemId: id, title: "R\(id): \(r["text"] as? String ?? "")")) } }
        for m in (arch["memories"] as? [[String: Any]] ?? []).prefix(15) { let id = num(m, "id"); if id > 0 { items.append(ArchivedItem(kind: "memory", itemId: id, title: "\((m["key"] as? String ?? "").replacingOccurrences(of: "_", with: " ")): \(m["value"] as? String ?? "")")) } }
        for o in (arch["objects"] as? [[String: Any]] ?? []).prefix(10) { let id = num(o, "id"); if id > 0 { items.append(ArchivedItem(kind: "object", itemId: id, title: "\(o["kind"] as? String ?? "item"): \(o["title"] as? String ?? "#\(id)")")) } }
        let res = (d["research_backing"] as? [[String: Any]] ?? []).map { ResearchBackingItem(area: $0["area"] as? String ?? "", summary: $0["summary"] as? String ?? "", sources: $0["sources"] as? [String] ?? []) }
        let ilOn = (d["index_life"] as? [String: Any])?["enabled"] as? Bool ?? false
        return KnowledgeHealth(activeRules: num(rr, "active"), archivedRules: num(rr, "archived"), activeMemories: num(mm, "active"), archivedMemories: num(mm, "archived"), indexLifeEnabled: ilOn, decisions: decs, archived: items, research: res)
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
    init(_ group: [TaskItem]) {
        tasks = group
        focus = group.first { $0.status == "needs" } ?? group.first { $0.status == "working" }
            ?? group.first { IdeStore.pending.contains($0.status) } ?? group[0]
    }
    static func grouped(_ tasks: [TaskItem]) -> [BoardSession] {
        let nonDrop = tasks.filter { $0.status != "dropped" }
        let ids = Set(nonDrop.map(\.id))
        let newest = nonDrop.filter { !($0.parentTaskId > 0 && ids.contains($0.parentTaskId) && $0.status != "needs") }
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
