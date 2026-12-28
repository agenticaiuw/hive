import AppKit; import Foundation; import SwiftUI

struct PromptTraceSummary: Equatable {
    let steps, subagents, thinking: Int; let thinkingDurationMs: Int64; let hasTrace: Bool
    init(steps: Int, subagents: Int, thinking: Int, thinkingDurationMs: Int64 = 0, hasTrace: Bool) {
        self.steps = steps; self.subagents = subagents; self.thinking = thinking; self.thinkingDurationMs = thinkingDurationMs; self.hasTrace = hasTrace
    }
    static let empty = PromptTraceSummary(steps: 0, subagents: 0, thinking: 0, thinkingDurationMs: 0, hasTrace: false)
    static func parse(_ raw: Any?) -> PromptTraceSummary {
        guard let d = raw as? [String: Any] else { return .empty }
        let st = (d["steps"] as? NSNumber)?.intValue ?? 0, su = (d["subagents"] as? NSNumber)?.intValue ?? 0, th = (d["thinking"] as? NSNumber)?.intValue ?? 0
        let dur = max(Int64(0), (d["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0)
        return PromptTraceSummary(steps: st, subagents: su, thinking: th, thinkingDurationMs: dur, hasTrace: (d["has_trace"] as? Bool) ?? (st > 0 || su > 0 || th > 0))
    }
    func label(isLive: Bool) -> String {
        let thLbl = thinkingDurationMs > 0 ? TraceCraftHelpers.formatThoughtSummary(durationMs: thinkingDurationMs, live: isLive, defaultLabel: "Thinking") : "\(thinking) \(thinking == 1 ? "thought" : "thoughts")"
        let p = [steps > 0 ? "\(steps) \(steps == 1 ? "step" : "steps")" : "", subagents > 0 ? "\(subagents) \(subagents == 1 ? "subagent" : "subagents")" : "", (thinking > 0 && steps == 0 && subagents == 0) ? thLbl : ""].filter { !$0.isEmpty }
        let h = isLive ? "Live trace" : "Trace"; return p.isEmpty ? h : "\(h) (\(p.joined(separator: ", ")))"
    }
}
struct PromptTimelineAttachment: Identifiable, Equatable {
    let id, name, path: String
    static func parseList(_ raw: Any?) -> [PromptTimelineAttachment] {
        (raw as? [Any] ?? []).enumerated().compactMap { i, el in
            if let p = el as? String, !p.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { let nm = (p as NSString).lastPathComponent; return .init(id: "\(i):\(p)", name: nm.isEmpty ? p : nm, path: p) }
            guard let d = el as? [String: Any] else { return nil }
            let p = (d["path"] as? String ?? d["url"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines), nm = (d["name"] as? String ?? d["title"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let lbl = !nm.isEmpty ? nm : ((p as NSString).lastPathComponent.isEmpty ? p : (p as NSString).lastPathComponent)
            return (!lbl.isEmpty || !p.isEmpty) ? .init(id: "\(i):\(p.isEmpty ? lbl : p)", name: lbl, path: p.isEmpty ? lbl : p) : nil
        }
    }
}

struct PromptTimelineTask: Identifiable, Equatable {
    let id: Int; let title, status: String; let updated: Int64; let unread: Bool; let activeSubagentId, activeSubagentName: String
    static func parse(_ d: [String: Any]) -> PromptTimelineTask? {
        let tid = (d["id"] as? NSNumber)?.intValue ?? 0; guard tid > 0 else { return nil }
        return .init(id: tid, title: d["title"] as? String ?? "", status: (d["status"] as? String ?? "").lowercased(), updated: (d["updated"] as? NSNumber)?.int64Value ?? 0, unread: (d["unread"] as? Bool) ?? (((d["unread"] as? NSNumber)?.intValue ?? 0) != 0), activeSubagentId: (d["active_subagent_id"] as? String) ?? ((d["active_subagent_id"] as? NSNumber)?.stringValue ?? ""), activeSubagentName: d["active_subagent_name"] as? String ?? "")
    }
}

struct PromptTimelineItem: Identifiable, Equatable {
    let id: String; let at: Int64; let text, who, senderName, senderProject: String; let senderTaskId: Int
    let attachments: [PromptTimelineAttachment]; let tasks: [PromptTimelineTask]; let traceSummary: PromptTraceSummary
    var isHandoff: Bool { who == "handoff" }
    var numericId: Int64 { Int64(id.split(separator: ":").last.map(String.init) ?? id) ?? 0 }
    static func parse(_ d: [String: Any]) -> PromptTimelineItem? {
        let pid = (d["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ((d["id"] as? NSNumber)?.stringValue ?? ""); guard !pid.isEmpty else { return nil }
        return .init(id: pid, at: (d["at"] as? NSNumber)?.int64Value ?? 0, text: d["text"] as? String ?? "", who: (d["who"] as? String ?? "owner").lowercased(), senderName: d["sender_name"] as? String ?? "", senderProject: d["sender_project"] as? String ?? "", senderTaskId: (d["sender_task_id"] as? NSNumber)?.intValue ?? 0, attachments: PromptTimelineAttachment.parseList(d["attachments"]), tasks: (d["tasks"] as? [[String: Any]] ?? []).compactMap(PromptTimelineTask.parse), traceSummary: PromptTraceSummary.parse(d["trace_summary"]))
    }
}

struct PromptTimelineData: Equatable {
    let project: String; let taskId: Int; let hasMore: Bool; let nextBeforeAt: Int64; let prompts: [PromptTimelineItem]
    static func parse(_ r: [String: Any]) -> PromptTimelineData {
        .init(project: r["project"] as? String ?? "", taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, hasMore: (r["has_more"] as? Bool) ?? false, nextBeforeAt: (r["next_before_at"] as? NSNumber)?.int64Value ?? 0, prompts: (r["prompts"] as? [[String: Any]] ?? []).compactMap(PromptTimelineItem.parse))
    }
    @MainActor static func synthesize(tasks: [TaskItem], allTasks: [TaskItem], subagents: [SubagentItem], projects: [ProjectItem]) -> [PromptTimelineItem] {
        let raw = tasks.filter { $0.status != "dropped" && !$0.isOwnerTask && !$0.isSubagentTask }
        let vis = CalmRailModel.filterVisibleSessionTasks(raw, allTasks: allTasks, subagents: subagents, projects: projects)
        let list = vis.isEmpty ? raw : vis
        guard !list.isEmpty else { return [] }
        var order: [String] = [], buckets: [String: [TaskItem]] = [:]
        for t in list {
            let q = t.quote.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            let k = !q.isEmpty ? "q:\(q.prefix(120).lowercased())" : (t.threadRootId > 0 ? "th:\(t.threadRootId)" : "t:\(t.id)")
            if buckets[k] == nil { order.append(k) }; buckets[k, default: []].append(t)
        }
        return order.compactMap { k -> PromptTimelineItem? in
            guard let g = buckets[k], !g.isEmpty else { return nil }
            let ord = g.sorted { let a = $0.at > 0 ? $0.at : $0.updated, b = $1.at > 0 ? $1.at : $1.updated; return (a, $0.id) < (b, $1.id) }
            let at: Int64 = ord.compactMap { t -> Int64? in let ts = t.at > 0 ? t.at : t.updated; return ts > 0 ? ts : nil }.min() ?? 0
            let qTxt = ord.lazy.map { $0.quote.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty }
            let fallbackTxt = CalmRailModel.cleanTitle(ord[0].title.isEmpty ? ord[0].displayTitle : ord[0].title)
            let text = qTxt ?? (fallbackTxt.isEmpty ? "Prompt" : fallbackTxt)
            let mapped = ord.map { t -> PromptTimelineTask in
                let b = CalmRailModel.activeBackingSubagentItem(for: t, allTasks: allTasks, subagents: subagents, projects: projects)
                return PromptTimelineTask(id: t.id, title: t.title.isEmpty ? t.displayTitle : t.title, status: t.status, updated: t.updated > 0 ? t.updated : t.at, unread: CalmRailModel.isTaskUnreadDone(t), activeSubagentId: b?.id ?? "", activeSubagentName: b?.name ?? "")
            }
            return PromptTimelineItem(id: "syn:\(k)", at: at, text: text, who: "owner", senderName: "", senderProject: "", senderTaskId: 0, attachments: [], tasks: mapped, traceSummary: .empty)
        }.sorted { ($0.at, $0.id) < ($1.at, $1.id) }
    }
}

struct PromptTraceStep: Identifiable, Equatable {
    let id, label, filePath, kind, output, status, durationText: String; let added, removed: Int; let at: Int64
    var isRunning: Bool { ["working", "running", "inprogress", "in_progress"].contains(status) }
    var isFailed: Bool { ["failed", "error"].contains(status) }
    var hasOutput: Bool { !output.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private static let fileActionRe = try? NSRegularExpression(pattern: #"^(read|edit|write|patch|create|update|open|view|modified|edited|wrote)\s+([^\s'"]+)"#, options: [.caseInsensitive])

    static func parse(_ d: [String: Any], idx: Int) -> PromptTraceStep {
        let pick = { (m: [String: Any], ks: [String]) -> String in ks.compactMap { (m[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? "" }
        let args = (d["arguments"] as? [String: Any]) ?? (d["args"] as? [String: Any]) ?? [:], rawId = (d["id"] as? String) ?? ((d["id"] as? NSNumber)?.stringValue ?? "s-\(idx)"), rawText = pick(d, ["text"]), rawWho = pick(d, ["who"]).lowercased()
        let parsed = !rawText.isEmpty && ["tool", "tool-item", "command", "files", "edit", "read", "file", "search", "error", "subagent"].contains(rawWho) ? ChatEntry.fromStepRow(id: idx, who: rawWho, text: rawText)?.entry : nil
        let tool = pick(d, ["tool", "kind"]), cmd = pick(d, ["command"]), ep = pick(d, ["path", "file_path", "target_file"]), argPath = ep.isEmpty ? pick(args, ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "target_file"]) : ep
        let pf = (parsed?.stepKind == "edit" || parsed?.stepKind == "read") ? (parsed?.stepInput.split(separator: "\n", maxSplits: 1).first.map(String.init)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "") : ""
        let rawLbl = pick(d, ["label", "summary"])
        let label = !rawLbl.isEmpty ? rawLbl : (!cmd.isEmpty ? "exec \(cmd)" : (!tool.isEmpty && !argPath.isEmpty ? "\(tool) \(argPath)" : (parsed?.text.isEmpty == false ? parsed!.text : (!rawText.isEmpty ? rawText : (!tool.isEmpty ? tool : "Step")))))
        var filePath = !argPath.isEmpty ? argPath : pf
        if filePath.isEmpty, let re = fileActionRe {
            let probe = !rawText.isEmpty ? rawText : label, pns = probe as NSString
            if let m = re.firstMatch(in: probe, range: NSRange(location: 0, length: pns.length)), m.range(at: 2).location != NSNotFound {
                let cand = pns.substring(with: m.range(at: 2)).trimmingCharacters(in: CharacterSet(charactersIn: ".,;:)"))
                let ext = ((cand as NSString).lastPathComponent as NSString).pathExtension.lowercased()
                if FileMentionLinker.isValidExtension(ext) || cand.hasPrefix("/api/files/") { filePath = cand }
            }
        }
        let lowTool = tool.lowercased(), lowLbl = label.lowercased()
        let kind: String = parsed?.stepKind.isEmpty == false ? parsed!.stepKind
            : ((rawWho == "command" || !cmd.isEmpty || lowLbl.hasPrefix("exec ") || lowLbl.hasPrefix("$ ")) ? "cmd"
                : ((rawWho == "edit" || lowTool.contains("edit") || lowTool.contains("write") || lowTool.contains("patch") || lowLbl.hasPrefix("edit ") || lowLbl.hasPrefix("edited ") || lowLbl.hasPrefix("wrote ")) ? "edit"
                    : ((rawWho == "search" || lowTool.contains("search") || lowTool.contains("grep") || lowTool.contains("glob") || lowLbl.hasPrefix("search ") || lowLbl.hasPrefix("searched ") || lowLbl.hasPrefix("grep ")) ? "search"
                        : ((rawWho == "read" || rawWho == "file" || lowTool.contains("read") || lowTool.contains("view") || lowLbl.hasPrefix("read ") || lowLbl.hasPrefix("viewed ") || !filePath.isEmpty) ? "read" : "tool"))))
        let rawOut = pick(d, ["output", "detail"]), stepOut = !rawOut.isEmpty ? rawOut : (parsed?.stepOutput ?? "")
        let cleanOut = IdeStore.isRawJSONPayload(stepOut) ? "" : IdeStore.stripTrailingEndTurn(stepOut)
        let st = rawWho == "error" ? "error" : pick(d, ["status"]).lowercased(), durMs = (d["duration_ms"] as? NSNumber)?.intValue ?? 0
        let dur = ["working", "running", "inprogress", "in_progress"].contains(st) ? "running" : (durMs > 0 ? (durMs >= 1000 ? String(format: "%.1fs", Double(durMs) / 1000.0) : "\(durMs)ms") : "")
        return .init(id: rawId, label: label, filePath: filePath, kind: kind, output: cleanOut, status: st, durationText: dur, added: (d["added"] as? NSNumber)?.intValue ?? (parsed?.stepAdded ?? 0), removed: (d["removed"] as? NSNumber)?.intValue ?? (parsed?.stepRemoved ?? 0), at: (d["at"] as? NSNumber)?.int64Value ?? 0)
    }
}

struct PromptTraceThought: Equatable {
    let at: Int64; let text: String; let durationMs: Int64
    init(at: Int64, text: String, durationMs: Int64 = 0) { self.at = at; self.text = text; self.durationMs = durationMs }
}
struct PromptTraceData: Equatable {
    let thinking: [String]; let thinkingItems: [PromptTraceThought]; let explicitThinkingDurationMs: Int64; let steps: [PromptTraceStep]; let subagents: [SubagentItem]
    init(thinking: [String], thinkingItems: [PromptTraceThought], explicitThinkingDurationMs: Int64 = 0, steps: [PromptTraceStep], subagents: [SubagentItem]) {
        self.thinking = thinking; self.thinkingItems = thinkingItems; self.explicitThinkingDurationMs = explicitThinkingDurationMs; self.steps = steps; self.subagents = subagents
    }
    var thinkingDurationMs: Int64 {
        let summed = thinkingItems.reduce(Int64(0)) { $0 + max(0, $1.durationMs) }; if summed > 0 { return summed }
        if explicitThinkingDurationMs > 0 { return explicitThinkingDurationMs }
        let ts = thinkingItems.map(\.at).filter { $0 > 0 }; guard let firstAt = ts.min() else { return 0 }
        var best = max(Int64(0), (ts.max() ?? firstAt) - firstAt)
        if let nextAt = steps.map(\.at).filter({ $0 > firstAt && $0 - firstAt < 3_600_000 }).min() { best = max(best, nextAt - firstAt) }
        return best
    }
    static func parse(_ raw: [String: Any]) -> PromptTraceData {
        let r = (raw["trace"] as? [String: Any]) ?? raw; var items: [PromptTraceThought] = []
        if let a = r["thinking"] as? [String] { items = a.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.map { PromptTraceThought(at: 0, text: $0) } }
        else if let a = r["thinking"] as? [[String: Any]] {
            items = a.compactMap { d in
                let t = (d["text"] as? String ?? d["content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                guard !t.isEmpty else { return nil }
                let dur = max(Int64(0), (d["duration_ms"] as? NSNumber)?.int64Value ?? (d["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0)
                return PromptTraceThought(at: (d["at"] as? NSNumber)?.int64Value ?? 0, text: t, durationMs: dur)
            }
        }
        else if let one = (r["thinking"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !one.isEmpty { items = [PromptTraceThought(at: 0, text: one)] }
        let topDur = max(Int64(0), (r["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0)
        return .init(thinking: items.map(\.text), thinkingItems: items, explicitThinkingDurationMs: topDur, steps: (r["steps"] as? [[String: Any]] ?? []).enumerated().map { PromptTraceStep.parse($1, idx: $0) }, subagents: (r["subagents"] as? [[String: Any]] ?? []).map(SubagentItem.init))
    }
}

@MainActor final class PromptTimelineStore: ObservableObject {
    static let shared = PromptTimelineStore()
    @Published var byScope: [String: PromptTimelineData] = [:]; @Published var loadingScopes: Set<String> = []
    @Published var tracesByPrompt: [String: PromptTraceData] = [:]; @Published var loadingTraces: Set<String> = []
    static func traceCacheKey(promptId: String, projectSlug: String, taskId: Int?) -> String {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let scope = !slug.isEmpty ? "proj:\(slug)" : (taskId.map { "task:\($0)" } ?? "global")
        return "\(scope)|\(promptId.trimmingCharacters(in: .whitespacesAndNewlines))"
    }
}

extension IdeStore {
    nonisolated static func encodedPromptIdPathSegment(_ raw: String) -> String {
        var allowed = CharacterSet.alphanumerics; allowed.insert(charactersIn: "-._~")
        return raw.addingPercentEncoding(withAllowedCharacters: allowed) ?? raw
    }
    func fetchPromptTimeline(projectSlug: String, taskId: Int?, beforeAt: Int64 = 0, silent: Bool = false) {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines), scope = !slug.isEmpty ? "proj:\(slug.lowercased())" : (taskId.map { "task:\($0)" } ?? "")
        guard !scope.isEmpty else { return }
        let tl = PromptTimelineStore.shared; if !silent && tl.loadingScopes.contains(scope) { return }; if !silent { tl.loadingScopes.insert(scope) }
        let base = !slug.isEmpty ? "/api/projects/\(Self.encodedProjectSlugPathSegment(slug))/timeline" : "/api/tasks/\(taskId ?? 0)/timeline"
        Task {
            defer { tl.loadingScopes.remove(scope) }
            guard let res = await api("GET", beforeAt > 0 ? "\(base)?before_at=\(beforeAt)" : base, timeout: 12, idempotent: true, silent: true) as? [String: Any] else { return }
            let p = PromptTimelineData.parse(res)
            if beforeAt > 0, let cur = tl.byScope[scope] { var seen = Set(p.prompts.map(\.id)); tl.byScope[scope] = PromptTimelineData(project: p.project, taskId: p.taskId, hasMore: p.hasMore, nextBeforeAt: p.nextBeforeAt, prompts: p.prompts + cur.prompts.filter { seen.insert($0.id).inserted }) }
            else { tl.byScope[scope] = p }
        }
    }
    func fetchPromptTrace(promptId: String, projectSlug: String = "", taskId: Int? = nil, force: Bool = false) {
        let clean = promptId.trimmingCharacters(in: .whitespacesAndNewlines), slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines), tl = PromptTimelineStore.shared
        let key = PromptTimelineStore.traceCacheKey(promptId: clean, projectSlug: slug, taskId: taskId)
        guard !clean.isEmpty, (force || tl.tracesByPrompt[key] == nil), !tl.loadingTraces.contains(key) else { return }
        tl.loadingTraces.insert(key)
        let enc = Self.encodedPromptIdPathSegment(clean)
        let q = !slug.isEmpty ? "?project=\(Self.encodedPromptIdPathSegment(slug))" : ((taskId ?? 0) > 0 ? "?task_id=\(taskId!)" : "")
        Task { defer { tl.loadingTraces.remove(key) }; if let res = await api("GET", "/api/prompts/\(enc)/trace\(q)", timeout: 12, idempotent: true, silent: true) as? [String: Any] { tl.tracesByPrompt[key] = PromptTraceData.parse(res) } }
    }
}

struct PromptTimelineView: View {
    @ObservedObject var s: IdeStore; @ObservedObject private var tl = PromptTimelineStore.shared
    let projectSlug: String; let taskId: Int?; let projectLabel: String; let sortedSubs: [SubagentItem]
    let onOpenTask: (Int) -> Void; let onOpenProject: (String) -> Void; let onOpenAgentTask: (Int) -> Void
    @State private var expandedTraces: Set<String> = []; @State private var expandedThinking: Set<String> = []
    @State private var expandedGroups: Set<String> = []; @State private var expandedStepOutputs: Set<String> = []
    private var scopeKey: String { !projectSlug.isEmpty ? "proj:\(projectSlug.lowercased())" : (taskId.map { "task:\($0)" } ?? "") }
    private var localBaseDir: String? { projectSlug.isEmpty ? nil : s.resolvedProjectBaseDir(slug: projectSlug) }
    private func relTime(_ ms: Int64) -> String { guard ms > 0 else { return "" }; let a = IdeStore.ago(s.now, ms); return (a.isEmpty || a == "now" || a.hasSuffix("ago") || a.contains(" ")) ? a : "\(a) ago" }

    private func liveTaskMeta(_ pt: PromptTimelineTask) -> (glyph: TaskStatusGlyph, badge: String, isAlert: Bool, isReadDone: Bool, time: String) {
        let live = s.allTasks.first { $0.id == pt.id }, st = live?.status ?? pt.status
        let subW = !pt.activeSubagentId.isEmpty || (live.map { CalmRailModel.isSubagentBackedWorking($0, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects) } ?? false)
        let done = live.map(CalmRailModel.isTaskDone) ?? (st == "done"), unread = live.map(CalmRailModel.isTaskUnreadDone) ?? (done && pt.unread), err = live.map { $0.status == "needs" && $0.effectiveNeedsIsError } ?? false
        let glyph: TaskStatusGlyph = (st == "working" || subW) ? .running : (st == "needs" ? (err ? .error : .waiting) : (done ? (unread ? .unreadDone : .readDone) : (st == "waiting_on" ? .dependency : .idle)))
        let badge = (st == "working" || subW) ? "Running" : (st == "needs" ? (err ? "Needs attention" : "Waiting") : (st == "waiting_on" ? "Waiting" : ((st == "open" || st == "queued") ? "Queued" : "")))
        let ts = live?.updated ?? pt.updated; return (glyph, badge, err, done && !unread, ts > 0 ? IdeStore.ago(s.now, ts) : "")
    }

    private var fallbackTasks: [TaskItem] {
        if !projectSlug.isEmpty {
            return CalmRailModel.buildProjectLead(slug: projectSlug, allTasks: s.allTasks, projects: s.projects, liveSubagents: sortedSubs).leadAgent?.tasks ?? []
        }
        guard let tid = taskId else { return [] }
        let gk = s.allTasks.first(where: { $0.id == tid && !$0.isOwnerTask })?.groupKey
        return s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && (gk != nil ? $0.groupKey == gk : $0.id == tid) }
    }

    var body: some View {
        let data = tl.byScope[scopeKey], loading = tl.loadingScopes.contains(scopeKey)
        let serverPrompts = data?.prompts ?? []
        let prompts = (!serverPrompts.isEmpty ? serverPrompts : PromptTimelineData.synthesize(tasks: fallbackTasks, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects)).sorted { ($0.at, $0.numericId, $0.id) < ($1.at, $1.numericId, $1.id) }
        let sig = "\(scopeKey)|\(s.allTasks.count)|\(s.allTasks.map(\.updated).max() ?? 0)"
        VStack(alignment: .leading, spacing: 18) {
            if let data, data.hasMore, data.nextBeforeAt > 0 {
                Button { s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId, beforeAt: data.nextBeforeAt) } label: {
                    HStack(spacing: 6) { if loading { Spinner() }; Text("Load earlier prompts").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted) }
                        .frame(maxWidth: .infinity).frame(height: 32).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor()
            }
            if loading && prompts.isEmpty { HStack(spacing: 8) { Spinner(); Text("Loading prompts…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(.vertical, 16) }
            else if prompts.isEmpty { FlatHairlineList { Text("No prompts in \(projectLabel.isEmpty ? "this session" : projectLabel) yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 16) } }
            else { ForEach(prompts) { promptBlock($0) } }
        }
        .onAppear { s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId) }
        .onChange(of: sig) { _, _ in s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId, silent: data != nil) }
    }

    @ViewBuilder private func promptBlock(_ p: PromptTimelineItem) -> some View {
        let isLive = p.tasks.contains { liveTaskMeta($0).glyph == .running }, traceOpen = expandedTraces.contains(p.id)
        VStack(alignment: .leading, spacing: 6) {
            if !p.isHandoff { HStack { Text("You").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Spacer(); let ts = relTime(p.at); if !ts.isEmpty { Text(ts).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) } }.padding(.horizontal, 2) }
            VStack(alignment: .leading, spacing: 0) {
                if p.isHandoff {
                    let lbl = !p.senderName.isEmpty ? p.senderName : (!p.senderProject.isEmpty ? p.senderProject : "Agent")
                    let openSender: () -> Void = { if !p.senderProject.isEmpty { onOpenProject(p.senderProject) } else if p.senderTaskId > 0 { onOpenAgentTask(p.senderTaskId) } }
                    HStack(spacing: 6) {
                        Image(systemName: "envelope").font(.system(size: 11)).foregroundStyle(Ink.link); Text("Message from").font(Ink.metaFont).foregroundStyle(Ink.muted)
                        Button(lbl, action: openSender).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link).lineLimit(1); Spacer(minLength: 6)
                        if p.at > 0 { Text(IdeStore.ago(s.now, p.at)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                        if !p.senderProject.isEmpty || p.senderTaskId > 0 { Button(action: openSender) { HStack(spacing: 3) { Text("Open agent").font(Ink.metaFont(.medium)); Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)) }.foregroundStyle(Ink.link).padding(.horizontal, 8).frame(height: 22).background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor() }
                    }.padding(.horizontal, 14).padding(.vertical, 9).background(Ink.side); Hair()
                }
                VStack(alignment: .leading, spacing: 8) {
                    Text(p.text).font(Ink.bodyFont).foregroundStyle(Ink.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    if !p.attachments.isEmpty { HStack(spacing: 6) { ForEach(p.attachments) { att in Button { _ = s.openFileTab(path: att.path, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir) } label: { HStack(spacing: 5) { FileTypeIcon(path: att.path, size: 12); Text(att.name).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1) }.padding(.horizontal, 7).frame(height: 24).background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor().help(att.path) } } }
                }.padding(.horizontal, 14).padding(.vertical, 12)
                ForEach(p.tasks) { pt in
                    Hair(); let m = liveTaskMeta(pt), ttl = CalmRailModel.cleanTitle(pt.title), isExc = m.glyph == .waiting || m.glyph == .error
                    Button { onOpenTask(pt.id) } label: {
                        HStack(spacing: 10) {
                            TaskStatusIcon(m.glyph); Text(ttl.isEmpty ? "Untitled task" : ttl).font(Ink.bodyFont(.medium)).foregroundStyle(m.isReadDone ? Ink.muted : Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                            if !m.badge.isEmpty { Text(m.badge).font(Ink.metaFont(.medium)).foregroundStyle(m.isAlert ? Ink.alert : ((isExc || m.glyph == .running) ? Ink.honey : Ink.faint)).padding(.horizontal, isExc ? 8 : 0).frame(height: 20).background(isExc ? (m.isAlert ? Ink.alertBg : Ink.honeyBg) : Color.clear, in: RoundedRectangle(cornerRadius: 5)).fixedSize() }
                            if !m.time.isEmpty && m.badge != "Queued" { Text(m.time).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
                        }.padding(.horizontal, 14).frame(minHeight: 40).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                }
                if p.traceSummary.hasTrace || isLive {
                    Hair()
                    Button { if traceOpen { expandedTraces.remove(p.id) } else { expandedTraces.insert(p.id); s.fetchPromptTrace(promptId: p.id, projectSlug: projectSlug, taskId: taskId, force: isLive) } } label: {
                        HStack(spacing: 6) { Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(traceOpen ? 90 : 0)); Text(p.traceSummary.label(isLive: isLive)).font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint); Spacer() }.padding(.horizontal, 14).frame(height: 36).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    if traceOpen { traceBody(p, isLive: isLive) }
                }
            }.background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
        }
    }

    @ViewBuilder private func traceStepRow(_ st: PromptTraceStep, promptId: String, indented: Bool = false) -> some View {
        let openable = !st.filePath.isEmpty, outKey = "\(promptId):\(st.id)", outOpen = expandedStepOutputs.contains(outKey)
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                if st.isRunning { Spinner(accent: true) } else { Image(systemName: st.isFailed ? "xmark" : "checkmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(st.isFailed ? Ink.alert : Ink.faint).frame(width: 12) }
                if openable { FileTypeIcon(path: st.filePath, size: 13) }
                Text(st.label).font(mono(11.5)).foregroundStyle(openable ? Ink.text : Ink.muted).lineLimit(1).truncationMode(.middle).frame(maxWidth: .infinity, alignment: .leading)
                if st.hasOutput { Button(outOpen ? "Hide" : "Output") { if outOpen { expandedStepOutputs.remove(outKey) } else { expandedStepOutputs.insert(outKey) } }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint) }
                if st.added > 0 { Text("+\(st.added)").font(mono(11)).foregroundStyle(Ink.good).fixedSize() }
                if st.removed > 0 { Text("-\(st.removed)").font(mono(11)).foregroundStyle(Ink.alert).fixedSize() }
                if !st.durationText.isEmpty { Text(st.durationText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(st.isRunning ? Ink.honey : Ink.faint).fixedSize() }
            }.padding(.leading, indented ? 18 : 6).padding(.trailing, 6).frame(minHeight: 30).contentShape(Rectangle())
                .onTapGesture { if openable { _ = s.openFileTab(path: st.filePath, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir) } else if st.hasOutput { if outOpen { expandedStepOutputs.remove(outKey) } else { expandedStepOutputs.insert(outKey) } } }.handCursor()
            if outOpen && st.hasOutput {
                Text(TraceCraftHelpers.renderAnsiTerminalOutput(st.output, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir)).font(mono(11.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    .environment(\.openURL, OpenURLAction { url in s.openHiveTarget(url.absoluteString, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir); return .handled }).padding(.leading, indented ? 28 : 16).padding(.trailing, 8).padding(.bottom, 6)
            }
        }
    }

    @ViewBuilder private func traceBody(_ p: PromptTimelineItem, isLive: Bool) -> some View {
        let traceKey = PromptTimelineStore.traceCacheKey(promptId: p.id, projectSlug: projectSlug, taskId: taskId)
        let trace = tl.tracesByPrompt[traceKey], loading = tl.loadingTraces.contains(traceKey)
        VStack(alignment: .leading, spacing: 10) {
            if loading && trace == nil { HStack(spacing: 8) { Spinner(); Text("Loading trace…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(.vertical, 6) }
            else if let trace {
                if !trace.thinking.isEmpty {
                    let open = expandedThinking.contains(p.id), dur = trace.thinkingDurationMs > 0 ? trace.thinkingDurationMs : p.traceSummary.thinkingDurationMs
                    let thinkLabel = TraceCraftHelpers.formatThoughtSummary(durationMs: dur, live: isLive, defaultLabel: "Thinking")
                    VStack(alignment: .leading, spacing: 0) {
                        Button { if open { expandedThinking.remove(p.id) } else { expandedThinking.insert(p.id) } } label: { HStack(spacing: 6) { Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(open ? 90 : 0)); Text(thinkLabel).font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.muted); Spacer() }.padding(.horizontal, 12).frame(height: 32).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
                        if open { Hair(); Text(trace.thinking.joined(separator: "\n\n")).font(Ink.metaFont).foregroundStyle(Ink.muted).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(12) }
                    }.background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                }
                if !trace.steps.isEmpty {
                    let groups = TraceCraftHelpers.groupPromptSteps(trace.steps)
                    FlatHairlineList {
                        ForEach(Array(groups.enumerated()), id: \.element.id) { idx, grp in
                            if idx > 0 { Hair() }
                            if grp.isSingle, let only = grp.steps.first { traceStepRow(only, promptId: p.id) }
                            else {
                                let gKey = "\(p.id):\(grp.id)", gOpen = expandedGroups.contains(gKey)
                                VStack(alignment: .leading, spacing: 0) {
                                    Button { if gOpen { expandedGroups.remove(gKey) } else { expandedGroups.insert(gKey) } } label: { HStack(spacing: 6) { Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(gOpen ? 90 : 0)).frame(width: 12); Text(grp.summary).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1); Spacer() }.padding(.horizontal, 6).frame(minHeight: 30).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
                                    if gOpen { ForEach(grp.steps) { st in Hair().opacity(0.45); traceStepRow(st, promptId: p.id, indented: true) } }
                                }
                            }
                        }
                    }
                }
                if !trace.subagents.isEmpty {
                    FlatHairlineList {
                        ForEach(Array(trace.subagents.enumerated()), id: \.element.id) { idx, sub in
                            if idx > 0 { Hair() }
                            let meta = [sub.model, sub.effort].filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: ", ")
                            HStack(spacing: 10) {
                                TaskStatusIcon(sub.isError ? .error : (sub.isOwnerWaiting ? .waiting : (sub.isWorking ? .running : .readDone)))
                                VStack(alignment: .leading, spacing: 1) { Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1); if !meta.isEmpty { Text(meta).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1) } }.frame(maxWidth: .infinity, alignment: .leading)
                                Button { _ = s.openSubagentTab(subId: sub.id, title: sub.name.isEmpty ? "Subagent" : sub.name, taskId: taskId ?? sub.taskId, projectSlug: projectSlug) } label: { Text("Inspect").font(Ink.metaFont(.medium)).foregroundStyle(sub.isWorking ? Ink.honey : Ink.muted).padding(.horizontal, 9).frame(height: 24).background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(sub.isWorking ? Ink.honey.opacity(0.45) : Ink.line)) }.buttonStyle(HandPlain()).handCursor()
                            }.padding(.horizontal, 6).padding(.vertical, 8)
                        }
                    }
                }
            } else { Text("No trace details recorded.").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.vertical, 4) }
        }.padding(.horizontal, 14).padding(.bottom, 12)
    }
}
