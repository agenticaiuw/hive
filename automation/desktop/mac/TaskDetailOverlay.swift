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
                        if ImageLightboxPanel.shared.isVisible { return false }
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
    let onSelectTask: (Int) -> Void
    let onToggleKeepUnread: (TaskItem) -> Void

    var body: some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let title = item.map { CalmRailModel.cleanTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? "Task"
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
                    .frame(maxWidth: 180, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(HandPlain()).handCursor()
                .help("Back to \(backLabel) (Esc)")
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                if let item {
                    TaskStatusIcon(task: item)
                }
                Text(title)
                    .font(Ink.bodyFont(.medium))
                    .foregroundStyle(Ink.text)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .help(title)
                Spacer(minLength: 8)
                if let item {
                    let durText = CalmRailModel.compactDurationSummary(for: item, now: s.now, allTasks: s.allTasks, projects: s.projects)
                    if !durText.isEmpty {
                        Text(durText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).lineLimit(1).fixedSize()
                    }
                }
                UnreadNavStepper(nav: unreadNav, onStep: onStepUnread)
                Button { s.rightPanelOpen.toggle() } label: {
                    Image(systemName: "sidebar.right").font(.system(size: 12.5, weight: .medium))
                        .foregroundStyle(s.rightPanelOpen ? Ink.honey : Ink.muted)
                        .padding(.horizontal, 8).frame(height: 28)
                        .background(s.rightPanelOpen ? Ink.honeyBg : Ink.card, in: RoundedRectangle(cornerRadius: 7))
                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(s.rightPanelOpen ? Ink.honey.opacity(0.45) : Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help(s.rightPanelOpen ? "Hide right panel (⌘\\)" : "Toggle right panel (⌘\\)")
            }
            .padding(.horizontal, 24).frame(height: 48)
            .background(Ink.bg)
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
                        associatedTask: item,
                        docked: true
                    )
                    .id("task-overlay-composer-\(item.id)")
                    .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56)
                    .frame(maxWidth: .infinity)
                    .background(Ink.card)
                }
            } else {
                VStack(spacing: 10) {
                    Spinner()
                    Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint)
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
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

    var body: some View {
        HStack(spacing: 10) {
            Button(action: onOpen) {
                HStack(spacing: 10) {
                    TaskStatusIcon(glyph)
                    Text(title)
                        .font(Ink.bodyFont(.medium))
                        .foregroundStyle(dimmed ? Ink.muted : Ink.text)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if followUpCount > 0, let onToggleThread {
                Button(action: onToggleThread) {
                    HStack(spacing: 4) {
                        Text("\(followUpCount) \(followUpCount == 1 ? "follow-up" : "follow-ups")")
                            .font(Ink.metaFont(.medium).monospacedDigit())
                        Image(systemName: threadExpanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: 9.5, weight: .semibold))
                    }
                    .foregroundStyle(Ink.faint)
                    .padding(.horizontal, 6).frame(height: 22)
                    .contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help(threadExpanded ? "Collapse follow-ups" : "Expand follow-ups")
            }
            if isDone, let onToggleRead, hovering {
                Button(action: onToggleRead) {
                    Image(systemName: isUnread ? "checkmark" : "circle.fill")
                        .font(.system(size: isUnread ? 10.5 : 6, weight: .semibold))
                        .foregroundStyle(Ink.muted)
                        .frame(width: 22, height: 22)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                        .contentShape(RoundedRectangle(cornerRadius: 5))
                }.buttonStyle(HandPlain()).handCursor().help(isUnread ? "Mark read" : "Mark unread")
            }
            if !duration.isEmpty {
                Text(duration).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).lineLimit(1).fixedSize()
            }
            if !right.isEmpty {
                if exception {
                    Text(right).font(Ink.metaFont(.medium)).foregroundStyle(alert ? Ink.alert : Ink.honey)
                        .padding(.horizontal, 8).frame(height: 22)
                        .background(alert ? Ink.alertBg : Ink.honeyBg, in: RoundedRectangle(cornerRadius: 6)).fixedSize()
                } else {
                    Text(right).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).lineLimit(1).fixedSize()
                }
            }
            Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
        }
        .padding(.horizontal, isChild ? 10 : 14)
        .frame(minHeight: isChild ? 36 : 42)
        .background(hovering ? Ink.hover.opacity(0.45) : Color.clear, in: RoundedRectangle(cornerRadius: isChild ? 6 : 0))
        .onHover { hovering = $0 }
        .help(title)
        .contextMenu {
            if isDone, let onToggleRead {
                Button { onToggleRead() } label: {
                    Label(isUnread ? "Mark read" : "Mark unread", systemImage: isUnread ? "checkmark.circle" : "circle.fill")
                }
            }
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
