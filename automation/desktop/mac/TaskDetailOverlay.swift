import AppKit
import SwiftUI

struct UnreadReviewSnapshot: Equatable {
    let total, position: Int
    let prevId, nextId: Int?
    let prevTip, nextTip, curProjLabel: String
}

@MainActor struct FastProjectIndex {
    let lookup: CalmRailModel.ProjectLookup
    init(projects: [ProjectItem]) { lookup = CalmRailModel.projectLookup(for: projects) }
    func canonicalSlug(_ raw: String) -> String { CalmRailModel.canonicalProjectSlug(raw, lookup: lookup) }
    func isSecondarySubagent(_ task: TaskItem) -> Bool { CalmRailModel.isSecondaryProjectSubagent(task, lookup: lookup) }
    func label(for slug: String) -> String { CalmRailModel.projectLabel(for: slug, lookup: lookup) }
}

struct OwnerBlockedTaskRef: Identifiable, Equatable { let id: Int; let title, status: String }
struct OwnerTaskOutcomeExtra: Equatable { let blockedTasks: [OwnerBlockedTaskRef]; let latestContext: String }

@MainActor enum OwnerTaskOutcomeCache {
    static var extras: [Int: OwnerTaskOutcomeExtra] = [:]
    static func update(taskId: Int, from r: [String: Any]) {
        let blocked = (r["blocked_tasks"] as? [[String: Any]] ?? []).compactMap { m -> OwnerBlockedTaskRef? in
            let bid = (m["id"] as? NSNumber)?.intValue ?? 0; guard bid > 0 else { return nil }
            return OwnerBlockedTaskRef(id: bid, title: m["title"] as? String ?? "", status: m["status"] as? String ?? "")
        }
        let ctx = (r["latest_context"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !blocked.isEmpty || !ctx.isEmpty { extras[taskId] = OwnerTaskOutcomeExtra(blockedTasks: blocked, latestContext: ctx) }
        else { extras.removeValue(forKey: taskId) }
    }
}

enum TaskStepDisplayHelpers {
    private static let runningStates: Set<String> = ["inprogress", "in_progress", "running", "pending", "started", "working"]
    private static func canonJSON(_ v: Any) -> String {
        if let dict = v as? [String: Any] {
            return "{\(dict.keys.filter { !$0.hasPrefix("_") }.sorted().map { "\($0)=\(canonJSON(dict[$0] ?? ""))" }.joined(separator: ","))}"
        }
        if let arr = v as? [Any] { return "[\(arr.map(canonJSON).joined(separator: ","))]" }
        if let s = v as? String { return s.split(whereSeparator: \.isWhitespace).joined(separator: " ") }
        return String(describing: v)
    }
    private struct Meta { let scope, callId, sig: String; let running: Bool; let score: Int }
    private static func meta(for st: TaskLogStep) -> Meta {
        let who = st.who.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let scope = st.subagentName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let raw = st.text.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsed = ChatEntry.fromStepRow(id: st.id, who: st.who, text: st.text)?.entry
        var score = raw.count + st.diff.count + st.filePath.count * 4 + (st.added + st.removed) * 8 + (parsed?.stepOutput.count ?? 0) * 2
        if raw.hasPrefix("{"), let d = raw.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] {
            let sOf: (String) -> String = { (o[$0] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
            let cid = ["id", "call_id", "tool_call_id"].map(sOf).first { !$0.isEmpty } ?? ""
            let running = runningStates.contains(sOf("status").lowercased())
            score += ["output", "result", "summary", "text"].map { sOf($0).count }.reduce(0, +) * 2 + (running ? 0 : 10_000)
            let tool = ["tool", "name", "type"].map { sOf($0).lowercased() }.first { !$0.isEmpty } ?? who
            let argObj = o["arguments"] ?? o["args"] ?? o["parameters"]
            let target = argObj.map(canonJSON) ?? (["command", "path", "file_path", "label"].map(sOf).first { !$0.isEmpty } ?? (parsed?.text.lowercased() ?? ""))
            return Meta(scope: scope, callId: cid, sig: "\(who)|\(tool)|\(target)", running: running, score: score)
        }
        let normLbl = (parsed?.text.isEmpty == false ? parsed!.text : raw).split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
        return Meta(scope: scope, callId: "", sig: "\(who)|\(normLbl)", running: false, score: score)
    }
    private static func merge(_ old: TaskLogStep, _ new: TaskLogStep, _ om: Meta, _ nm: Meta) -> (TaskLogStep, Bool) {
        let pickNew = (om.running && !nm.running) || (om.running == nm.running && nm.score >= om.score)
        let (w, l) = pickNew ? (new, old) : (old, new)
        return (TaskLogStep(id: w.id, at: max(w.at, l.at), who: w.who, text: w.text, subagentName: w.subagentName.isEmpty ? l.subagentName : w.subagentName, source: w.source.isEmpty ? l.source : w.source, filePath: w.filePath.isEmpty ? l.filePath : w.filePath, diff: w.diff.isEmpty ? l.diff : w.diff, added: w.added > 0 ? w.added : l.added, removed: w.removed > 0 ? w.removed : l.removed), pickNew)
    }
    static func coalesceStepRows(_ rows: [(step: TaskLogStep, sub: SubagentItem?)]) -> [(step: TaskLogStep, sub: SubagentItem?)] {
        var out: [(step: TaskLogStep, sub: SubagentItem?)] = [], metas: [Meta] = [], byId: [String: Int] = [:]
        for row in rows {
            if row.sub != nil || row.step.who == "subagent" { out.append(row); metas.append(meta(for: row.step)); continue }
            let m = meta(for: row.step), idKey = m.callId.isEmpty ? "" : "\(m.scope)|\(m.callId)"
            if !idKey.isEmpty, let idx = byId[idKey] {
                let (merged, picked) = merge(out[idx].step, row.step, metas[idx], m)
                out[idx] = (merged, nil); if picked { metas[idx] = m }; continue
            }
            if let idx = (max(0, out.count - 4)..<out.count).reversed().first(where: { out[$0].sub == nil && metas[$0].scope == m.scope && metas[$0].sig == m.sig && (metas[$0].running || $0 + 1 == out.count) }) {
                let (merged, picked) = merge(out[idx].step, row.step, metas[idx], m)
                out[idx] = (merged, nil); if !idKey.isEmpty { byId[idKey] = idx }; if picked { metas[idx] = m }; continue
            }
            if !idKey.isEmpty { byId[idKey] = out.count }
            out.append(row); metas.append(m)
        }
        return out
    }
    static func visibleSubagentLabel(at idx: Int, in rows: [(step: TaskLogStep, sub: SubagentItem?)], primarySubNames: Set<String>, distinctSubCount: Int) -> String {
        guard idx >= 0, idx < rows.count, rows[idx].sub == nil, rows[idx].step.source == "subagent", distinctSubCount > 1 else { return "" }
        let raw = rows[idx].step.subagentName.trimmingCharacters(in: .whitespacesAndNewlines), low = raw.lowercased()
        guard !raw.isEmpty, !primarySubNames.contains(low) else { return "" }
        if idx > 0, rows[idx - 1].sub == nil, rows[idx - 1].step.source == "subagent",
           rows[idx - 1].step.subagentName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == low { return "" }
        return raw
    }
}

struct OwnerTaskActionBlockView: View {
    let item: TaskItem; let detail: TaskOutcomeDetail?; let extra: OwnerTaskOutcomeExtra?; let allTasks: [TaskItem]
    let baseDir: String?; let projectSlug: String?; let onQuote: (String) -> Void; let onOpenLink: (String) -> Void; let onSelectTask: (Int) -> Void

    private static func cleanOwnerCopy(_ raw: String) -> String {
        let s = TaskOutcomeWorkspaceView.stripBlockedPrefix(raw).trimmingCharacters(in: .whitespacesAndNewlines)
        let low = s.lowercased()
        let boilerplate = ["[ready]", "[unblocked]", "[done]", "prerequisite #", "new task #", "starting…", "completed by owner"]
        return (s.isEmpty || boilerplate.contains(where: { low.hasPrefix($0) })) ? "" : s
    }
    static func blockedTasks(for item: TaskItem, extra: OwnerTaskOutcomeExtra?, allTasks: [TaskItem]) -> [OwnerBlockedTaskRef] {
        var map: [Int: OwnerBlockedTaskRef] = [:]
        for t in allTasks where t.id != item.id && t.status != "done" && t.status != "dropped" && t.dependsOn.contains(item.id) {
            map[t.id] = OwnerBlockedTaskRef(id: t.id, title: t.title.isEmpty ? t.displayTitle : t.title, status: t.status)
        }
        for b in extra?.blockedTasks ?? [] where b.id != item.id && b.status != "done" && b.status != "dropped" && map[b.id] == nil { map[b.id] = b }
        return map.values.sorted { $0.id < $1.id }
    }
    static func contextSections(item: TaskItem, detail: TaskOutcomeDetail?, extra: OwnerTaskOutcomeExtra?) -> [(label: String, body: String)] {
        let title = item.title.trimmingCharacters(in: .whitespacesAndNewlines)
        let need = cleanOwnerCopy((detail?.need.isEmpty == false) ? detail!.need : item.need)
        let why = cleanOwnerCopy((detail?.why.isEmpty == false) ? detail!.why : item.why)
        let rawQuote = cleanOwnerCopy((detail?.quote.isEmpty == false) ? detail!.quote : item.quote)
        let quote = rawQuote.caseInsensitiveCompare(title) == .orderedSame ? "" : rawQuote
        let out = cleanOwnerCopy((detail?.outcome.isEmpty == false) ? detail!.outcome : (!item.outcome.isEmpty ? item.outcome : item.progress))
        let latest = cleanOwnerCopy(extra?.latestContext ?? "")
        let ordered: [(String, String)] = [("What’s needed", need), ("Context", why), ("Request", quote), ("Latest update", out), ("Context", latest)]
        var sections: [(String, String)] = [], seen: [String] = []
        for (lbl, text) in ordered where !text.isEmpty && !TaskOutcomeWorkspaceView.isDuplicateWaitingCopy(text, of: seen) {
            sections.append((sections.isEmpty ? "What’s needed" : lbl, text)); seen.append(text)
            if sections.count >= 2 { break }
        }
        return sections
    }
    private func statusText(_ st: String) -> String { st == "waiting_on" ? "Up next" : (st == "working" ? "In progress" : (st == "needs" ? "Waiting" : "Queued")) }

    var body: some View {
        let blocked = Self.blockedTasks(for: item, extra: extra, allTasks: allTasks)
        let sections = Self.contextSections(item: item, detail: detail, extra: extra)
        VStack(alignment: .leading, spacing: 16) {
            if !sections.isEmpty {
                ForEach(Array(sections.enumerated()), id: \.offset) { _, sec in
                    VStack(alignment: .leading, spacing: 5) {
                        Text(sec.label).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.honey)
                        RichOutcomeView(markdown: sec.body, baseDir: baseDir, projectSlug: projectSlug, onQuote: onQuote, onOpenLink: onOpenLink)
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 5) {
                    Text("What’s needed").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.honey)
                    Text(blocked.isEmpty ? "Waiting on your action. Reply below or click Mark done when finished." : "Waiting on your review or go-ahead to unblock the \(blocked.count == 1 ? "task" : "tasks") below. Reply below or click Mark done when ready.")
                        .font(Ink.bodyFont).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            if !blocked.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Blocking \(blocked.count) \(blocked.count == 1 ? "task" : "tasks")").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.muted)
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(blocked.enumerated()), id: \.element.id) { idx, b in
                            if idx > 0 { Hair().opacity(0.6) }
                            Button { onSelectTask(b.id) } label: {
                                HStack(spacing: 8) {
                                    Image(systemName: "clock").font(.system(size: 11)).foregroundStyle(Ink.honey)
                                    Text(CalmRailModel.cleanTitle(b.title.isEmpty ? "Task #\(b.id)" : b.title)).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                    Text(statusText(b.status)).font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize()
                                    Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint)
                                }.padding(.horizontal, 12).padding(.vertical, 9).contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                    }.background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                }
            }
        }
    }
}

struct OwnerTaskReplyBar: View {
    let item: TaskItem; @ObservedObject var s: IdeStore
    @State private var draft = ""; @State private var busy = false
    var body: some View {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let blockedCount = OwnerTaskActionBlockView.blockedTasks(for: item, extra: OwnerTaskOutcomeCache.extras[item.id], allTasks: s.allTasks).count
        VStack(alignment: .leading, spacing: 8) {
            TextField("Reply, leave a decision note, or mark done…", text: $draft, axis: .vertical)
                .textFieldStyle(.plain).font(Ink.bodyFont).foregroundStyle(Ink.text).lineLimit(1...4)
                .padding(.horizontal, 12).padding(.vertical, 9).background(Ink.bg, in: RoundedRectangle(cornerRadius: 9)).overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Ink.line))
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                if !trimmed.isEmpty {
                    Button("Send reply") {
                        busy = true; s.replyToOwnerTask(item, text: trimmed) { ok in busy = false; if ok { draft = "" } }
                    }.buttonStyle(Pill()).disabled(busy)
                }
                Button(blockedCount > 0 ? "Mark done & unblock" : "Mark done") {
                    busy = true; s.completeOwnerTask(item, note: trimmed) { ok in busy = false; if ok { draft = "" } }
                }.buttonStyle(Pill(primary: true)).disabled(busy)
            }
        }.padding(.horizontal, 24).padding(.vertical, 12)
    }
}

@MainActor struct UnreadReviewSession {
    private(set) var queue: [Int] = []
    private(set) var active = false
    private(set) var originSlug = ""
    private static let byRecency: (TaskItem, TaskItem) -> Bool = { ($0.updated, $0.id) > ($1.updated, $1.id) }

    static func isUnread(_ t: TaskItem, lookup: CalmRailModel.ProjectLookup) -> Bool {
        t.status != "dropped" && !t.isOwnerTask && !t.isSubagentTask
            && !CalmRailModel.isSecondaryProjectSubagent(t, lookup: lookup)
            && (!t.isBackgroundService || t.status == "needs")
            && (IdeStore.isPanelTaskUnread(t) || CalmRailModel.isTaskUnreadDone(t))
    }
    static func isUnread(_ t: TaskItem, projects: [ProjectItem]) -> Bool { isUnread(t, lookup: CalmRailModel.projectLookup(for: projects)) }

    private func merged(_ tasks: [TaskItem], _ lookup: CalmRailModel.ProjectLookup) -> [Int] {
        var seen = Set(queue)
        return queue + tasks.filter { Self.isUnread($0, lookup: lookup) && seen.insert($0.id).inserted }.sorted(by: Self.byRecency).map(\.id)
    }

    private static func findStep(_ list: [Int], from idx: Int?, delta: Int, byId: [Int: TaskItem]) -> Int? {
        var i = idx.map { $0 + delta } ?? (delta > 0 ? 0 : -1)
        while i >= 0 && i < list.count { if let t = byId[list[i]], t.status != "dropped" { return i }; i += delta }
        return nil
    }

    static func firstUnreadId(tasks: [TaskItem], projects: [ProjectItem], project: String = "", agentKey: String = "") -> Int? {
        var tmp = UnreadReviewSession(); tmp.open(0, tasks: tasks, projects: projects, project: project, agentKey: agentKey); return tmp.queue.first
    }

    mutating func open(_ id: Int, tasks: [TaskItem], projects: [ProjectItem], project: String = "", agentKey: String = "") {
        let pl = CalmRailModel.projectLookup(for: projects)
        active = true; originSlug = CalmRailModel.canonicalProjectSlug(project, lookup: pl)
        let prefA = agentKey.trimmingCharacters(in: .whitespacesAndNewlines), hasP = CalmRailModel.isNamedProject(originSlug)
        let unread = tasks.filter { Self.isUnread($0, lookup: pl) }
        let pri = unread.filter { (!prefA.isEmpty && $0.groupKey == prefA) || (hasP && CalmRailModel.canonicalProjectSlug($0.project, lookup: pl) == originSlug) }
        let priIds = Set(pri.map(\.id))
        queue = (pri.sorted(by: Self.byRecency) + unread.filter { !priIds.contains($0.id) }.sorted(by: Self.byRecency)).map(\.id)
    }

    mutating func sync(_ tasks: [TaskItem], _ projects: [ProjectItem]) { if active { queue = merged(tasks, CalmRailModel.projectLookup(for: projects)) } }
    mutating func reset() { active = false; queue.removeAll(); originSlug = "" }

    mutating func step(_ delta: Int, from tid: Int, tasks: [TaskItem], projects: [ProjectItem]) -> Int? {
        guard active, delta != 0 else { return nil }
        queue = merged(tasks, CalmRailModel.projectLookup(for: projects))
        let byId = Dictionary(uniqueKeysWithValues: tasks.map { ($0.id, $0) })
        return Self.findStep(queue, from: queue.firstIndex(of: tid), delta: delta > 0 ? 1 : -1, byId: byId).map { queue[$0] }
    }

    func snapshot(tid: Int, tasks: [TaskItem], projects: [ProjectItem]) -> UnreadReviewSnapshot {
        guard active else { return .init(total: 0, position: 0, prevId: nil, nextId: nil, prevTip: "No unread tasks", nextTip: "No unread tasks", curProjLabel: "") }
        let pl = CalmRailModel.projectLookup(for: projects)
        let eff = merged(tasks, pl), byId = Dictionary(uniqueKeysWithValues: tasks.map { ($0.id, $0) }), idx = eff.firstIndex(of: tid)
        let pI = Self.findStep(eff, from: idx, delta: -1, byId: byId), nI = Self.findStep(eff, from: idx, delta: 1, byId: byId)
        let tip: (Bool, Int?) -> String = { prev, i in
            guard let t = i.flatMap({ byId[eff[$0]] }) else { return eff.isEmpty ? "No unread tasks" : (prev ? "At first unread task" : "At last unread task") }
            let p = CalmRailModel.projectLabel(for: t.project, lookup: pl), title = CalmRailModel.cleanTitle(t.title.isEmpty ? t.displayTitle : t.title)
            return "\(prev ? "Previous" : "Next") unread\(p.isEmpty ? "" : " in \(p)") (\(prev ? "←, ⌥←, or ⌘[" : "→, ⌥→, or ⌘]"))\(title.isEmpty ? "" : " — \(title)")"
        }
        let curT = byId[tid], showP = !eff.isEmpty && curT != nil && (!CalmRailModel.isNamedProject(originSlug) || CalmRailModel.canonicalProjectSlug(curT!.project, lookup: pl) != originSlug)
        return .init(total: eff.count, position: idx.map { $0 + 1 } ?? 0, prevId: pI.map { eff[$0] }, nextId: nI.map { eff[$0] }, prevTip: tip(true, pI), nextTip: tip(false, nI), curProjLabel: showP ? CalmRailModel.projectLabel(for: curT!.project, lookup: pl) : "")
    }
}

private struct UnreadNavStepper: View {
    let nav: UnreadReviewSnapshot; let onStep: (Int) -> Void
    private func btn(_ prev: Bool) -> some View {
        let on = (prev ? nav.prevId : nav.nextId) != nil, tip = prev ? nav.prevTip : nav.nextTip
        return Button { onStep(prev ? -1 : 1) } label: {
            Image(systemName: prev ? "chevron.left" : "chevron.right").font(.system(size: 11, weight: .semibold))
                .foregroundStyle(on ? Ink.muted : Ink.faint.opacity(0.38)).frame(width: 24, height: 24).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).disabled(!on).handCursor().help(tip).accessibilityLabel(tip)
    }
    var body: some View {
        HStack(spacing: 6) {
            if !nav.curProjLabel.isEmpty { Text(nav.curProjLabel).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.tail).frame(maxWidth: 110, alignment: .trailing) }
            if nav.total > 0 { Text("\(nav.position) / \(nav.total)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
            HStack(spacing: 0) { btn(true); Rectangle().fill(Ink.line).frame(width: 1, height: 24); btn(false) }
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line)).clipShape(RoundedRectangle(cornerRadius: 6))
        }
    }
}

@MainActor private final class UnreadKeyBox { var canPrev = false, canNext = false; var onStep: (Int) -> Void = { _ in }, onEscape: () -> Void = {} }
private struct TaskOverlayUnreadKeyModifier: ViewModifier {
    let canPrev, canNext: Bool; let onStep: (Int) -> Void; var onEscape: (() -> Void)? = nil
    @State private var monitor: Any? = nil; @State private var box = UnreadKeyBox()
    func body(content: Content) -> some View {
        let _ = { box.canPrev = canPrev; box.canNext = canNext; box.onStep = onStep; box.onEscape = onEscape ?? {} }()
        content.onAppear {
            guard monitor == nil else { return }; let b = box
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
                if ev.keyCode == 53 && ev.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty {
                    return MainActor.assumeIsolated {
                        guard NSApp.keyWindow == NSApp.mainWindow || NSApp.mainWindow == nil else { return false }
                        if ImageLightboxPanel.shared.isVisible || VoiceEngine.shared.isActive { return false }
                        b.onEscape(); return true
                    } ? nil : ev
                }
                let m = ev.modifierFlags.intersection([.command, .option, .control, .shift])
                let d = m == .command ? (ev.keyCode == 33 ? -1 : ev.keyCode == 30 ? 1 : 0) : ((m.isEmpty || m == .option) ? (ev.keyCode == 123 ? -1 : ev.keyCode == 124 ? 1 : 0) : 0)
                guard d != 0 else { return ev }
                return MainActor.assumeIsolated {
                    guard NSApp.keyWindow == NSApp.mainWindow || NSApp.mainWindow == nil else { return false }
                    if ImageLightboxPanel.shared.isVisible { return false }
                    if m != .command, let r = NSApp.keyWindow?.firstResponder, (r as? NSTextView)?.isEditable == true || (r as? NSTextField)?.isEditable == true { return false }
                    guard (d < 0 && b.canPrev) || (d > 0 && b.canNext) else { return false }
                    b.onStep(d); return true
                } ? nil : ev
            }
        }.onDisappear { if let m = monitor { NSEvent.removeMonitor(m); monitor = nil } }
    }
}

struct TaskDetailOverlayCard: View {
    let tid: Int
    var backLabel: String = "Back"
    @ObservedObject var s: IdeStore
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    let focusToken: Int
    let keptUnread: Bool
    let unreadNav: UnreadReviewSnapshot
    let onStepUnread: (Int) -> Void
    let onClose: () -> Void
    let onQuote: (String) -> Void
    var onPickElement: ((WorkspaceElementRef) -> Void)? = nil
    let onSelectTask: (Int) -> Void
    let onToggleKeepUnread: (TaskItem) -> Void

    var body: some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let rawSessTasks = item.map { t in
            s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey }
        } ?? []
        let sessTasks = IdeStore.sortPanelTasks(rawSessTasks)

        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onClose) {
                    HStack(spacing: 5) {
                        Image(systemName: "arrow.left").font(.system(size: 11, weight: .semibold))
                        Text(backLabel).font(Ink.metaFont(.medium)).lineLimit(1).truncationMode(.tail)
                    }
                    .foregroundStyle(Ink.muted)
                    .frame(maxWidth: 240, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(HandPlain()).handCursor()
                .help("Back to \(backLabel) (Esc)")
                Spacer(minLength: 8)
                UnreadNavStepper(nav: unreadNav, onStep: onStepUnread)
                Button { s.rightPanelOpen.toggle() } label: {
                    Image(systemName: "sidebar.right").font(.system(size: 13, weight: .medium))
                        .foregroundStyle(s.rightPanelOpen ? Ink.text : Ink.muted)
                        .frame(width: 28, height: 28)
                        .background(s.rightPanelOpen ? Ink.hover : Ink.card, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help(s.rightPanelOpen ? "Hide right panel (⌘\\)" : "Toggle right panel (⌘\\)")
            }
            .padding(.horizontal, 24).frame(height: 48)
            .background(Ink.bg)
            Hair()
            if let item {
                TaskOutcomeWorkspaceView(item: item, sessionTasks: sessTasks, keptUnread: keptUnread, centeredMaxWidth: CalmRailModel.readableColumnMaxWidth, showInlineDecisionSubmit: true, s: s, onQuote: onQuote, onPickElement: onPickElement, onSelectTask: onSelectTask, onToggleKeepUnread: { onToggleKeepUnread(item) }).id(item.id)
                if item.isOwnerTask && item.status != "done" && item.status != "dropped" {
                    Hair()
                    OwnerTaskReplyBar(item: item, s: s).id("owner-reply-bar-\(item.id)")
                        .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity).background(Ink.card)
                } else if !item.isOwnerTask {
                    Hair()
                    Composer(s: s, files: s.filesBinding(for: IdeStore.taskDetailDraftKey(for: item.id)), pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, fullWidth: false, sessionLevel: true, associatedTask: item, docked: true)
                        .id("task-overlay-composer-\(item.id)").frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity).background(Ink.card)
                }
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Ink.bg)
        .modifier(TaskOverlayUnreadKeyModifier(canPrev: unreadNav.prevId != nil, canNext: unreadNav.nextId != nil, onStep: onStepUnread, onEscape: onClose))
        .onReceive(NotificationCenter.default.publisher(for: FileMentionLinker.dismissOverlayNotification)) { _ in onClose() }
    }
}

struct CalmRailTaskRowView: View {
    let glyph: TaskStatusGlyph
    let title: String
    let right: String
    var duration: String = ""
    let exception: Bool
    let alert: Bool
    let dimmed: Bool
    let isDone: Bool
    let isUnread: Bool
    var followUpCount: Int = 0
    var threadExpanded: Bool = false
    var isChild: Bool = false
    var onToggleThread: (() -> Void)? = nil
    var onToggleRead: (() -> Void)? = nil
    let onOpen: () -> Void
    @State private var hovering = false
    @State private var actionsOpen = false

    static func restingDisplayLabel(right: String, glyph: TaskStatusGlyph) -> String {
        let trimmed = right.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        return glyph == .running ? "Running" : ""
    }

    private func copyTitle() {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(title, forType: .string)
    }

    var body: some View {
        let rowH: CGFloat = isChild ? 36 : 42
        let hPad: CGFloat = isChild ? 10 : 14
        let showHover: Bool = hovering || actionsOpen
        let restingRight: String = Self.restingDisplayLabel(right: right, glyph: glyph)
        let isRunningText: Bool = !exception && glyph == .running
        let hoverBg: Color = Ink.card

        HStack(spacing: 10) {
            Button(action: onOpen) {
                HStack(spacing: 10) {
                    TaskStatusIcon(glyph)
                    Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(dimmed ? Ink.muted : Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxWidth: .infinity, minHeight: rowH, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if followUpCount > 0, let onToggleThread {
                Button(action: onToggleThread) {
                    HStack(spacing: 4) {
                        Text("\(followUpCount) \(followUpCount == 1 ? "follow-up" : "follow-ups")").font(Ink.metaFont(.medium).monospacedDigit())
                        Image(systemName: threadExpanded ? "chevron.down" : "chevron.right").font(.system(size: 9.5, weight: .semibold))
                    }.foregroundStyle(Ink.faint).padding(.horizontal, 6).frame(height: 22).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help(threadExpanded ? "Collapse follow-ups" : "Expand follow-ups")
            }
            if !restingRight.isEmpty {
                Button(action: onOpen) {
                    Group {
                        if exception {
                            Text(restingRight).font(Ink.metaFont(.medium)).foregroundStyle(alert ? Ink.alert : Ink.honey).padding(.horizontal, 8).frame(height: 22).background(alert ? Ink.alertBg : Ink.honeyBg, in: RoundedRectangle(cornerRadius: 6))
                        } else {
                            Text(restingRight).font(isRunningText ? Ink.metaFont(.medium) : Ink.metaFont.monospacedDigit()).foregroundStyle(isRunningText ? Ink.honey : Ink.faint)
                        }
                    }.lineLimit(1).fixedSize().frame(minHeight: rowH).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().opacity(showHover ? 0 : 1).allowsHitTesting(!showHover)
            }
        }
        .padding(.horizontal, hPad).frame(minHeight: rowH)
        .overlay(alignment: .trailing) {
            if showHover {
                HStack(spacing: 0) {
                    LinearGradient(colors: [hoverBg.opacity(0), hoverBg], startPoint: .leading, endPoint: .trailing).frame(width: 24, height: rowH).allowsHitTesting(false)
                    HStack(spacing: 4) {
                        if isDone, let onToggleRead {
                            Button(action: onToggleRead) { Text(isUnread ? "Mark read" : "Mark unread").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 6).frame(height: 24).contentShape(Rectangle()) }
                                .buttonStyle(HandPlain()).handCursor().help(isUnread ? "Mark as read" : "Mark as unread")
                        }
                        Button { actionsOpen.toggle() } label: { Image(systemName: "ellipsis").font(.system(size: 12, weight: .semibold)).foregroundStyle(actionsOpen ? Ink.text : Ink.muted).frame(width: 24, height: 24).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("More actions")
                        .popover(isPresented: $actionsOpen, arrowEdge: .bottom) {
                            VStack(alignment: .leading, spacing: 3) {
                                DarkPopoverRow(title: "Open task", icon: "arrow.up.right.square") { actionsOpen = false; onOpen() }
                                if isDone, let onToggleRead { DarkPopoverRow(title: isUnread ? "Mark as read" : "Mark as unread", icon: isUnread ? "checkmark.circle" : "circle.fill") { actionsOpen = false; onToggleRead() } }
                                DarkPopoverRow(title: "Copy title", icon: "doc.on.doc") { actionsOpen = false; copyTitle() }
                            }.padding(6).frame(minWidth: 168).background(Ink.card).preferredColorScheme(.dark)
                        }
                    }.padding(.trailing, hPad).frame(height: rowH).background(hoverBg)
                }
            }
        }
        .background(showHover ? hoverBg : Color.clear, in: RoundedRectangle(cornerRadius: isChild ? 6 : 0))
        .onHover { hovering = $0 }
        .help(title)
        .contextMenu {
            Button { onOpen() } label: { Label("Open task", systemImage: "arrow.up.right.square") }
            if isDone, let onToggleRead {
                Button { onToggleRead() } label: {
                    Label(isUnread ? "Mark as read" : "Mark as unread", systemImage: isUnread ? "checkmark.circle" : "circle.fill")
                }
            }
            Button { copyTitle() } label: { Label("Copy title", systemImage: "doc.on.doc") }
        }
    }
}

struct CalmRailThreadGroupView: View {
    let group: FollowUpThreadGroup
    @ObservedObject var s: IdeStore
    let sortedSubs: [SubagentItem]
    @Binding var keepUnreadIds: Set<Int>
    @Binding var expandedThreads: Set<Int>
    @Binding var collapsedThreads: Set<Int>
    let onOpenTask: (Int) -> Void

    private func toggleRead(_ task: TaskItem) {
        if CalmRailModel.isTaskUnreadDone(task) {
            keepUnreadIds.remove(task.id)
            s.markPanelTaskReadImmediately(task.id)
        } else {
            keepUnreadIds.insert(task.id)
            s.recordOptimisticUnread(task.id)
            s.setTaskReviewed(task, reviewed: false)
        }
    }

    var body: some View {
        let st = group.parent
        let m = CalmRailModel.rowMeta(for: st, now: s.now, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects)
        let isDoneSt = CalmRailModel.isTaskDone(st), isUnrdSt = CalmRailModel.isTaskUnreadDone(st)
        CalmRailTaskRowView(
            glyph: group.rolledGlyph,
            title: m.title,
            right: m.rightText,
            duration: m.durationText,
            exception: m.isException,
            alert: m.isAlert,
            dimmed: CalmRailModel.taskRowIsReadDone(st),
            isDone: isDoneSt,
            isUnread: isUnrdSt,
            followUpCount: group.children.count,
            threadExpanded: group.expanded,
            onToggleThread: group.children.isEmpty ? nil : {
                if group.expanded { expandedThreads.remove(group.rootKey); collapsedThreads.insert(group.rootKey) }
                else { collapsedThreads.remove(group.rootKey); expandedThreads.insert(group.rootKey) }
            },
            onToggleRead: isDoneSt ? { toggleRead(st) } : nil,
            onOpen: { onOpenTask(st.id) }
        )
        if group.expanded && !group.children.isEmpty {
            HStack(alignment: .top, spacing: 0) {
                Rectangle().fill(Color.white.opacity(0.10)).frame(width: 1).padding(.leading, 23).padding(.trailing, 10)
                VStack(spacing: 0) {
                    ForEach(group.children) { child in
                        let cm = CalmRailModel.rowMeta(for: child, now: s.now, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects)
                        let cDone = CalmRailModel.isTaskDone(child), cUnrd = CalmRailModel.isTaskUnreadDone(child)
                        CalmRailTaskRowView(
                            glyph: CalmRailModel.taskGlyph(for: child, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects),
                            title: cm.title,
                            right: cm.rightText,
                            duration: cm.durationText,
                            exception: cm.isException,
                            alert: cm.isAlert,
                            dimmed: CalmRailModel.taskRowIsReadDone(child),
                            isDone: cDone,
                            isUnread: cUnrd,
                            isChild: true,
                            onToggleRead: cDone ? { toggleRead(child) } : nil,
                            onOpen: { onOpenTask(child.id) }
                        )
                    }
                }.frame(maxWidth: .infinity)
            }.padding(.bottom, 6)
        }
    }
}
