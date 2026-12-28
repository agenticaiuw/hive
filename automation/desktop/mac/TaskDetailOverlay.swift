import AppKit
import SwiftUI

struct UnreadReviewSnapshot: Equatable {
    let total, position: Int
    let prevId, nextId: Int?
    let prevTip, nextTip, curProjLabel: String
}

@MainActor struct UnreadReviewSession {
    private(set) var queue: [Int] = []
    private(set) var active = false
    private(set) var originSlug = ""
    private static let byRecency: (TaskItem, TaskItem) -> Bool = { ($0.updated, $0.id) > ($1.updated, $1.id) }

    static func isUnread(_ t: TaskItem, projects: [ProjectItem]) -> Bool {
        t.status != "dropped" && !t.isOwnerTask && !t.isSubagentTask
            && !CalmRailModel.isSecondaryProjectSubagent(t, projects: projects)
            && (!t.isBackgroundService || t.status == "needs")
            && (IdeStore.isPanelTaskUnread(t) || CalmRailModel.isTaskUnreadDone(t))
    }

    private func merged(_ tasks: [TaskItem], _ projects: [ProjectItem]) -> [Int] {
        var seen = Set(queue)
        return queue + tasks.filter { Self.isUnread($0, projects: projects) && seen.insert($0.id).inserted }.sorted(by: Self.byRecency).map(\.id)
    }

    private static func findStep(_ list: [Int], from idx: Int?, delta: Int, byId: [Int: TaskItem]) -> Int? {
        var i = idx.map { $0 + delta } ?? (delta > 0 ? 0 : -1)
        while i >= 0 && i < list.count { if let t = byId[list[i]], t.status != "dropped" { return i }; i += delta }
        return nil
    }

    static func firstUnreadId(tasks: [TaskItem], projects: [ProjectItem], project: String = "", agentKey: String = "") -> Int? {
        var tmp = UnreadReviewSession()
        tmp.open(0, tasks: tasks, projects: projects, project: project, agentKey: agentKey)
        return tmp.queue.first
    }

    mutating func open(_ id: Int, tasks: [TaskItem], projects: [ProjectItem], project: String = "", agentKey: String = "") {
        active = true; originSlug = CalmRailModel.canonicalProjectSlug(project, projects: projects)
        let prefA = agentKey.trimmingCharacters(in: .whitespacesAndNewlines), hasP = CalmRailModel.isNamedProject(originSlug)
        let unread = tasks.filter { Self.isUnread($0, projects: projects) }
        let pri = unread.filter { (!prefA.isEmpty && $0.groupKey == prefA) || (hasP && CalmRailModel.canonicalProjectSlug($0.project, projects: projects) == originSlug) }
        let priIds = Set(pri.map(\.id))
        queue = (pri.sorted(by: Self.byRecency) + unread.filter { !priIds.contains($0.id) }.sorted(by: Self.byRecency)).map(\.id)
    }

    mutating func sync(_ tasks: [TaskItem], _ projects: [ProjectItem]) { if active { queue = merged(tasks, projects) } }
    mutating func reset() { active = false; queue.removeAll(); originSlug = "" }

    mutating func step(_ delta: Int, from tid: Int, tasks: [TaskItem], projects: [ProjectItem]) -> Int? {
        guard active, delta != 0 else { return nil }
        queue = merged(tasks, projects)
        let byId = Dictionary(uniqueKeysWithValues: tasks.map { ($0.id, $0) })
        return Self.findStep(queue, from: queue.firstIndex(of: tid), delta: delta > 0 ? 1 : -1, byId: byId).map { queue[$0] }
    }

    func snapshot(tid: Int, tasks: [TaskItem], projects: [ProjectItem]) -> UnreadReviewSnapshot {
        guard active else { return .init(total: 0, position: 0, prevId: nil, nextId: nil, prevTip: "No unread tasks", nextTip: "No unread tasks", curProjLabel: "") }
        let eff = merged(tasks, projects), byId = Dictionary(uniqueKeysWithValues: tasks.map { ($0.id, $0) }), idx = eff.firstIndex(of: tid)
        let pI = Self.findStep(eff, from: idx, delta: -1, byId: byId), nI = Self.findStep(eff, from: idx, delta: 1, byId: byId)
        let tip: (Bool, Int?) -> String = { prev, i in
            guard let t = i.flatMap({ byId[eff[$0]] }) else { return eff.isEmpty ? "No unread tasks" : (prev ? "At first unread task" : "At last unread task") }
            let p = CalmRailModel.projectLabel(for: t.project, projects: projects), title = CalmRailModel.cleanTitle(t.title.isEmpty ? t.displayTitle : t.title)
            return "\(prev ? "Previous" : "Next") unread\(p.isEmpty ? "" : " in \(p)") (\(prev ? "←, ⌥←, or ⌘[" : "→, ⌥→, or ⌘]"))\(title.isEmpty ? "" : " — \(title)")"
        }
        let curT = byId[tid], showP = !eff.isEmpty && curT != nil && (!CalmRailModel.isNamedProject(originSlug) || CalmRailModel.canonicalProjectSlug(curT!.project, projects: projects) != originSlug)
        return .init(total: eff.count, position: idx.map { $0 + 1 } ?? 0, prevId: pI.map { eff[$0] }, nextId: nI.map { eff[$0] }, prevTip: tip(true, pI), nextTip: tip(false, nI), curProjLabel: showP ? CalmRailModel.projectLabel(for: curT!.project, projects: projects) : "")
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

@MainActor private final class UnreadKeyBox { var canPrev = false, canNext = false; var onStep: (Int) -> Void = { _ in } }
private struct TaskOverlayUnreadKeyModifier: ViewModifier {
    let canPrev, canNext: Bool; let onStep: (Int) -> Void
    @State private var monitor: Any? = nil; @State private var box = UnreadKeyBox()
    func body(content: Content) -> some View {
        let _ = { box.canPrev = canPrev; box.canNext = canNext; box.onStep = onStep }()
        content.onAppear {
            guard monitor == nil else { return }; let b = box
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
                let m = ev.modifierFlags.intersection([.command, .option, .control, .shift])
                let d = m == .command ? (ev.keyCode == 33 ? -1 : ev.keyCode == 30 ? 1 : 0) : ((m.isEmpty || m == .option) ? (ev.keyCode == 123 ? -1 : ev.keyCode == 124 ? 1 : 0) : 0)
                guard d != 0 else { return ev }
                return MainActor.assumeIsolated {
                    guard NSApp.keyWindow == NSApp.mainWindow || NSApp.mainWindow == nil else { return false }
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
    let onSelectTask: (Int) -> Void
    let onToggleKeepUnread: (TaskItem) -> Void

    var body: some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let title = item.map { CalmRailModel.cleanTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? "Task"
        let rawSessTasks = item.map { t in
            s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey }
        } ?? []
        let sessTasks = IdeStore.sortPanelTasks(rawSessTasks)

        ModalBackdrop(onDismiss: onClose) {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    if let item {
                        TaskStatusIcon(task: item)
                    }
                    Text(title)
                        .font(Ink.subheadFont)
                        .foregroundStyle(Ink.text)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(title)
                    Spacer(minLength: 8)
                    UnreadNavStepper(nav: unreadNav, onStep: onStepUnread)
                    Button("Esc", action: onClose)
                        .buttonStyle(HandPlain()).handCursor()
                        .font(mono(12)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 8).frame(height: 24)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                        .help("Close task overlay (Esc), Focus reply (⌘⇧R)")
                }
                .padding(.horizontal, 18).padding(.vertical, 12)
                .background(Ink.card)
                Hair()
                if let item {
                    TaskOutcomeWorkspaceView(
                        item: item,
                        sessionTasks: sessTasks,
                        keptUnread: keptUnread,
                        centeredMaxWidth: CalmRailModel.readableColumnMaxWidth,
                        showInlineDecisionSubmit: true,
                        s: s,
                        onQuote: onQuote,
                        onSelectTask: onSelectTask,
                        onToggleKeepUnread: { onToggleKeepUnread(item) }
                    ).id(item.id)
                    if !item.isOwnerTask {
                        Hair()
                        Composer(
                            s: s,
                            files: s.filesBinding(for: IdeStore.taskDetailDraftKey(for: item.id)),
                            pendingQuote: $pendingQuote,
                            pendingElement: $pendingElement,
                            pendingAttachments: $pendingAttachments,
                            focusToken: focusToken,
                            fullWidth: false,
                            sessionLevel: true,
                            associatedTask: item
                        )
                        .id("task-overlay-composer-\(item.id)")
                        .padding(.horizontal, 12)
                        .background(Ink.bg)
                    }
                } else {
                    VStack(spacing: 10) {
                        Spinner()
                        Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minWidth: 560, idealWidth: 820, maxWidth: 860, minHeight: 460, idealHeight: 680, maxHeight: 760)
            .background(Ink.bg)
            .modifier(TaskOverlayUnreadKeyModifier(canPrev: unreadNav.prevId != nil, canNext: unreadNav.nextId != nil, onStep: onStepUnread))
            .onReceive(NotificationCenter.default.publisher(for: FileMentionLinker.dismissOverlayNotification)) { _ in onClose() }
        }
    }
}
