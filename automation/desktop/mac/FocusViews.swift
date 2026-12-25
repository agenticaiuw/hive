import AppKit
import SwiftUI
struct FocusNeedsItem: Identifiable, Equatable { let id: String; let taskId: Int; let project, prompt: String; let isApproval, isError: Bool }

extension IdeStore {
    static func splitFocusTasks(_ tasks: [TaskItem]) -> (agent: [TaskItem], personal: [TaskItem]) { (tasks.filter { !$0.isOwnerTask }, tasks.filter { $0.isOwnerTask && $0.status != "dropped" }) }
    var openOwnerTasks: [TaskItem] {
        let rank: (TaskItem) -> Int = { $0.status == "working" ? 0 : ($0.status == "open" ? 1 : ($0.status == "waiting_on" ? 2 : 3)) }
        return tasks.filter { $0.isOwnerTask && !["done", "dropped"].contains($0.status) }.sorted { a, b in
            let (ra, rb) = (rank(a), rank(b)); if ra != rb { return ra < rb }
            let (da, db) = (a.dueAt > 0 ? a.dueAt : Int64.max, b.dueAt > 0 ? b.dueAt : Int64.max); return da != db ? da < db : a.id > b.id
        }
    }
    var focusNeedsItems: [FocusNeedsItem] {
        var out: [FocusNeedsItem] = [], seenT: Set<Int> = [], seenA: Set<Int> = []
        for a in approvals where a.status == "pending" {
            if a.taskId > 0 { seenT.insert(a.taskId) }; if a.agentId > 0 { seenA.insert(a.agentId) }
            let proj = tasks.first { $0.id == a.taskId }.flatMap { sessionTag(for: $0)?.name } ?? (a.taskTitle.isEmpty ? "Approval" : a.taskTitle)
            out.append(.init(id: "apr:\(a.id)", taskId: a.taskId, project: proj, prompt: a.cleanSummary, isApproval: true, isError: false))
        }
        for sess in AgentsPage.homeGroups(HomeComposer.visibleSessions(sessions)).agents where sess.focus.status == "needs" {
            let t = sess.focus; if seenT.contains(t.id) || (t.agentId > 0 && seenA.contains(t.agentId)) { continue }
            seenT.insert(t.id); if t.agentId > 0 { seenA.insert(t.agentId) }
            let proj = sessionTag(for: t)?.name ?? t.displayTitle, raw = t.decisionPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            let prompt = (raw.isEmpty || raw.caseInsensitiveCompare(proj) == .orderedSame) ? (t.homeDetail.isEmpty ? "Needs your input" : t.homeDetail) : raw
            out.append(.init(id: "task:\(t.id)", taskId: t.id, project: proj, prompt: prompt, isApproval: false, isError: t.effectiveNeedsIsError))
        }
        return out
    }
    var focusAgentSessions: [BoardSession] { AgentsPage.homeGroups(HomeComposer.visibleSessions(sessions)).agents.filter { !$0.tasks.allSatisfy(\.isOwnerTask) } }
    func completeOwnerTask(_ item: TaskItem) {
        let ts = max(now, Int64(Date().timeIntervalSince1970 * 1000))
        if let i = tasks.firstIndex(where: { $0.id == item.id }) { tasks[i].status = "done"; tasks[i].reviewedAt = ts; tasks[i].updated = ts }
        Task { if await api("POST", "/api/tasks/\(item.id)/complete", body: ["outcome": "Completed by owner"]) != nil { flash("Completed “\(item.title)”") }; refreshState() }
    }
    func addOwnerTask(_ rawTitle: String, estimatedMins: Int = 0) {
        let clean = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines); guard !clean.isEmpty else { return }
        var body: [String: Any] = ["title": clean, "assignee": "owner"]; if estimatedMins > 0 { body["estimated_mins"] = estimatedMins }
        Task { if await api("POST", "/api/tasks", body: body) != nil { flash("Added “\(clean)”") }; refreshState() }
    }
}

struct FocusLayoutToggle: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        Button { s.focusLayout.toggle() } label: {
            HStack(spacing: 5) { Image(systemName: s.focusLayout ? "list.bullet" : "scope").font(.system(size: 10.5, weight: .medium)); Text(s.focusLayout ? "Classic" : "Focus").font(inter(12, .medium)) }
                .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)).contentShape(Capsule())
        }.buttonStyle(HandPlain()).handCursor().fixedSize().help(s.focusLayout ? "Switch to Classic layout" : "Switch to Focus layout")
    }
}

struct FocusPulseDot: View {
    var active = true, color = Ink.honey, size: CGFloat = 7; @State private var pulse = false
    var body: some View {
        ZStack {
            if active { Circle().stroke(color, lineWidth: 1.4).frame(width: size, height: size).scaleEffect(pulse ? 2.1 : 1.0).opacity(pulse ? 0 : 0.65).animation(.easeOut(duration: 1.9).repeatForever(autoreverses: false), value: pulse) }
            Circle().fill(color).frame(width: size, height: size)
        }.frame(width: size + 6, height: size + 6).onAppear { if active { pulse = true } }.onChange(of: active) { _, on in pulse = on }
    }
}

struct FocusHomeView: View {
    @ObservedObject var s: IdeStore
    @State private var focusTaskId: Int? = nil; @State private var upNextOpen = false
    @State private var newTaskTitle = ""; @State private var timerRunning = false; @State private var timerSecs = 0
    private let dockCols = [GridItem(.adaptive(minimum: 152, maximum: 220), spacing: 10)]
    private func submitNewTask() { let t = newTaskTitle.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; newTaskTitle = ""; s.addOwnerTask(t) }
    private var addOwnerTaskBar: some View {
        HStack(spacing: 8) {
            TextField("Add a personal task…", text: $newTaskTitle).textFieldStyle(.plain).font(inter(13)).onSubmit(submitNewTask).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
            Button("+ Add task", action: submitNewTask).buttonStyle(Pill()).disabled(newTaskTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
    }
    var body: some View {
        let queue = s.openOwnerTasks, current = focusTaskId.flatMap { id in queue.first { $0.id == id } } ?? queue.first
        let upNext = queue.filter { $0.id != current?.id }, allNeeds = s.focusNeedsItems, shownNeeds = Array(allNeeds.prefix(3))
        let sessions = s.focusAgentSessions, runningN = sessions.filter { $0.focus.status == "working" }.count
        ScrollView {
            VStack(alignment: .leading, spacing: 26) {
                VStack(alignment: .leading, spacing: 14) { // Chunk 1: Right Now
                    HStack(spacing: 8) {
                        Text("RIGHT NOW").font(inter(11, .semibold)).tracking(0.8).foregroundStyle(Ink.faint); Spacer()
                        if let current { let est = current.estimatedMins > 0 ? current.estimatedMins : 25, done = Int(current.activeMins.rounded()) + (timerSecs / 60); HStack(spacing: 5) { FocusPulseDot(active: timerRunning, color: Ink.honey, size: 6); Text(current.estimatedMins > 0 ? "\(max(1, est - done))m left of \(est)m" : (done > 0 ? "\(done)m active" : "Focus block")).font(inter(12, .medium).monospacedDigit()).foregroundStyle(Ink.honey) } }
                    }
                    if let current {
                        let pct = min(1.0, max(0.08, (current.activeMins * 60.0 + Double(timerSecs)) / Double(max(1, current.estimatedMins > 0 ? current.estimatedMins : 25) * 60)))
                        Text(current.title).font(inter(22, .semibold)).foregroundStyle(Ink.text).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                        GeometryReader { g in ZStack(alignment: .leading) { Capsule().fill(Ink.hover); Capsule().fill(Ink.honey).frame(width: max(12, g.size.width * pct)) } }.frame(height: 7)
                        let step = [current.progress, current.quote].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty && $0.caseInsensitiveCompare(current.title) != .orderedSame } ?? ""
                        if !step.isEmpty { HStack(spacing: 8) { Text("→").font(inter(13, .semibold)).foregroundStyle(Ink.honey); Text(step).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(1) }.padding(.horizontal, 12).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).background(Ink.hover.opacity(0.65), in: RoundedRectangle(cornerRadius: 10)) }
                        HStack(spacing: 8) {
                            Button("Done") { timerRunning = false; timerSecs = 0; focusTaskId = nil; s.completeOwnerTask(current) }.buttonStyle(Pill(primary: true))
                            Button(timerRunning ? "Pause" : "Start focus") { timerRunning.toggle() }.buttonStyle(Pill()); Spacer()
                            OverflowMenuButton(help: "Task actions") { close in DarkPopoverRow(title: "Rename…", icon: "pencil") { close(); s.promptRenameTask(current) }; DarkPopoverRow(title: "Open details", icon: "arrow.up.right") { close(); s.open(task: current.id) }; DarkPopoverRow(title: "Retire task", icon: "archivebox", destructive: true) { close(); s.retireTask(current.id, title: current.title) } }
                        }
                        Hair()
                        Button { upNextOpen.toggle() } label: { HStack(spacing: 8) { Text("Up next (\(upNext.count))").font(inter(12.5, .medium)).foregroundStyle(Ink.muted); Spacer(); Text(upNextOpen ? "Hide" : (upNext.first?.title ?? "Add task")).font(inter(12)).foregroundStyle(Ink.faint).lineLimit(1); Image(systemName: upNextOpen ? "chevron.up" : "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint) }.contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
                        if upNextOpen {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(upNext) { item in
                                    HStack(spacing: 8) {
                                        Button { focusTaskId = item.id; timerRunning = false; timerSecs = 0; upNextOpen = false } label: { HStack(spacing: 8) { Text(item.title).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1); Spacer(minLength: 6); if item.estimatedMins > 0 { Text("\(item.estimatedMins)m").font(inter(11.5).monospacedDigit()).foregroundStyle(Ink.faint) } }.contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
                                        OverflowMenuButton(help: "Task actions") { close in DarkPopoverRow(title: "Do now", icon: "scope") { close(); focusTaskId = item.id; upNextOpen = false }; DarkPopoverRow(title: "Rename…", icon: "pencil") { close(); s.promptRenameTask(item) }; DarkPopoverRow(title: "Mark done", icon: "checkmark.circle") { close(); s.completeOwnerTask(item) }; DarkPopoverRow(title: "Retire", icon: "archivebox", destructive: true) { close(); s.retireTask(item.id, title: item.title) } }
                                    }.padding(.horizontal, 10).padding(.vertical, 6).background(Ink.hover.opacity(0.45), in: RoundedRectangle(cornerRadius: 8))
                                }
                                addOwnerTaskBar.padding(.top, 2)
                            }
                        }
                    } else { Text("Clear focus").font(inter(20, .semibold)).foregroundStyle(Ink.text); Text("Add one personal task to anchor your next block.").font(inter(13)).foregroundStyle(Ink.muted); addOwnerTaskBar }
                }.padding(20).background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.honey.opacity(0.32)))

                VStack(alignment: .leading, spacing: 10) { // Chunk 2: Needs You (max 3 crisp 1-line rows)
                    HStack(spacing: 8) { Text("NEEDS YOU").font(inter(11, .semibold)).tracking(0.8).foregroundStyle(Ink.faint); if !allNeeds.isEmpty { Tag(text: "\(allNeeds.count)", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }; Spacer(); if allNeeds.count > 3 { Text("+\(allNeeds.count - 3) more").font(inter(12)).foregroundStyle(Ink.faint) } }
                    if shownNeeds.isEmpty { HStack(spacing: 9) { Circle().fill(Ink.good).frame(width: 7, height: 7); Text("All clear — nothing waiting on you.").font(inter(13)).foregroundStyle(Ink.muted); Spacer() }.padding(.horizontal, 14).padding(.vertical, 12).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line)) }
                    else { VStack(spacing: 6) { ForEach(shownNeeds) { item in Button { if item.taskId > 0 { s.open(task: item.taskId) }; if item.isApproval { ApprovalHUD.shared.focusForTyping() } } label: { HStack(spacing: 10) { Circle().fill(item.isError ? Ink.alert : Ink.honey).frame(width: 7, height: 7); Text(item.project).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1).fixedSize(); Text("—").font(inter(12.5)).foregroundStyle(Ink.faint); Text(item.prompt).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.tail); Spacer(minLength: 6); Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint) }.padding(.horizontal, 14).padding(.vertical, 11).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line)).contentShape(RoundedRectangle(cornerRadius: 12)) }.buttonStyle(HandPlain()).handCursor() } } }
                }

                VStack(alignment: .leading, spacing: 10) { // Chunk 3: Quiet Agents Dock
                    HStack(spacing: 8) { Text("AGENTS").font(inter(11, .semibold)).tracking(0.8).foregroundStyle(Ink.faint); Spacer(); if runningN > 0 { Text("\(runningN) running").font(inter(12).monospacedDigit()).foregroundStyle(Ink.faint) } }
                    if sessions.isEmpty { Text("No active sessions yet.").font(inter(13)).foregroundStyle(Ink.faint).padding(.vertical, 4) } else { LazyVGrid(columns: dockCols, alignment: .leading, spacing: 10) { ForEach(sessions) { agentToken($0) } } }
                }
                HomeComposer(s: s).padding(.top, 4)
            }.frame(maxWidth: 700, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 24).frame(maxWidth: .infinity)
        }.scrollIndicators(.never).task(id: timerRunning) { guard timerRunning else { return }; while !Task.isCancelled { try? await Task.sleep(for: .seconds(15)); if !Task.isCancelled { timerSecs += 15 } } }
    }
    private func agentToken(_ sess: BoardSession) -> some View {
        let t = sess.focus, working = t.status == "working", needs = t.status == "needs", done = t.status == "done"
        let unread = sess.unreadCount, latest = sess.tasks.map(\.updated).max() ?? t.updated, label = s.sessionTag(for: t)?.name ?? t.displayTitle
        let stateText = working ? "Working" : (needs ? "Waiting on you" : (done ? (unread > 0 ? "Ready" : IdeStore.ago(s.now, latest)) : t.statusLabel))
        return Button { if let rid = HomeComposer.linkedRealIds[t.id] { s.open(task: rid) } else if !HomeComposer.isOptimistic(t.id) { s.open(task: t.id) } } label: {
            VStack(alignment: .leading, spacing: 7) {
                HStack(spacing: 6) { FocusPulseDot(active: working, color: (working || needs) ? Ink.honey : (done ? Ink.good : Ink.faint), size: 7); Text(label).font(inter(13.5, .semibold)).foregroundStyle(Ink.text).lineLimit(1); Spacer(minLength: 4); if unread > 0 { Tag(text: "\(unread)", color: Ink.honey, fill: Ink.honeyBg).fixedSize() } }
                Text(stateText).font(inter(12)).foregroundStyle(needs ? Ink.honey : Ink.faint).lineLimit(1)
            }.padding(.horizontal, 13).padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line)).contentShape(RoundedRectangle(cornerRadius: 12))
        }.buttonStyle(HandPlain()).handCursor().contextMenu { if !HomeComposer.isOptimistic(t.id) { Button(sess.pinned ? "Unpin from Home" : "Pin to Home") { s.setPinned(t, pinned: !sess.pinned) }; if t.status != "dropped" { Divider(); Button("Retire", role: .destructive) { s.retireTask(t.id, title: t.displayTitle) } } } }
    }
}

struct FocusSessionHeader: View {
    let item: TaskItem; @ObservedObject var s: IdeStore; var leadingInset: CGFloat = 0; @State private var showTiming = false
    var body: some View {
        let timing = item.honestTiming(nowMs: s.now), rawLine = item.status == "needs" ? item.decisionPrompt : (item.status == "working" ? (SubagentsRail.workingHint(for: item, nowMs: s.now) ?? item.progress) : item.outcome)
        let verdict = rawLine.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? item.title
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                FocusPulseDot(active: item.status == "working", color: (item.status == "working" || item.status == "needs") ? Ink.honey : (item.status == "done" ? Ink.good : Ink.faint), size: 7)
                Text(verdict).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.tail); Spacer(minLength: 8)
                if !timing.active.isEmpty || !timing.state.isEmpty {
                    Button { showTiming.toggle() } label: {
                        HStack(spacing: 8) { if !timing.active.isEmpty { Text(timing.active).font(inter(11.5, .medium).monospacedDigit()).foregroundStyle(Ink.text) }; if !timing.active.isEmpty && !timing.state.isEmpty { Rectangle().fill(Ink.strong).frame(width: 1, height: 10) }; if !timing.state.isEmpty { Text(timing.state).font(inter(11.5, .medium)).foregroundStyle((item.timingPaused || item.status == "needs" || item.status == "working") ? Ink.honey : Ink.muted) } }.padding(.horizontal, 10).padding(.vertical, 4).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)).contentShape(Capsule())
                    }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Active compute vs human wait time").popover(isPresented: $showTiming, arrowEdge: .bottom) {
                        VStack(alignment: .leading, spacing: 6) { Text("Timing breakdown").font(inter(12, .semibold)).foregroundStyle(Ink.text); Text("Agent active: \(timing.active.isEmpty ? "0m" : timing.active)").font(inter(12).monospacedDigit()).foregroundStyle(Ink.muted); if item.humanWaitMins > 0 || item.timingPaused { Text("Waiting on you: \(item.humanWaitMins > 0 ? TaskItem.formatDuration(Int64((item.humanWaitMins * 60).rounded())) : "Paused now")").font(inter(12).monospacedDigit()).foregroundStyle(Ink.honey) }; if item.estimatedMins > 0 { Text("Estimate: \(item.estimatedMins)m").font(inter(12).monospacedDigit()).foregroundStyle(Ink.faint) } }.padding(12).frame(minWidth: 200, alignment: .leading).background(Ink.card).preferredColorScheme(.dark)
                    }
                }
            }.padding(.leading, 18 + leadingInset).padding(.trailing, 18).padding(.vertical, 8).background(Ink.side); Hair()
        }
    }
}

struct FocusPersonalDisclosure: View {
    let items: [TaskItem]; let selectedTaskId: Int?; @ObservedObject var s: IdeStore; let onSelectTask: (Int?) -> Void; @State private var open = false
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Hair().padding(.vertical, 4)
            Button { open.toggle() } label: { HStack(spacing: 6) { Text("Personal follow-ups (\(items.count))").font(inter(12, .medium)).foregroundStyle(Ink.muted); Spacer(); Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint) }.padding(.horizontal, 6).padding(.vertical, 4).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor()
            if open { ForEach(items) { item in let sel = selectedTaskId == item.id, done = item.status == "done"; Button { onSelectTask(item.id) } label: { HStack(spacing: 7) { Image(systemName: done ? "checkmark.circle.fill" : "circle").font(.system(size: 11.5)).foregroundStyle(done ? Ink.good : Ink.faint); Text(item.title).font(inter(12, sel ? .semibold : .regular)).foregroundStyle(done ? Ink.faint : Ink.text).lineLimit(1); Spacer(minLength: 4); Tag(text: "You", color: Ink.faint, fill: Ink.hover).fixedSize() }.padding(.horizontal, 8).padding(.vertical, 6).background(sel ? Ink.hover : Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(sel ? Ink.honey : Ink.line)).contentShape(RoundedRectangle(cornerRadius: 8)) }.buttonStyle(HandPlain()).handCursor().contextMenu { if !done { Button("Mark done") { s.completeOwnerTask(item) } } } } }
        }
    }
}
