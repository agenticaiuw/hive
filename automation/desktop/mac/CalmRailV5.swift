import AppKit
import Foundation
import SwiftUI

enum CalmRailRoute: Equatable {
    case home, project(String), agent(String, Int), task(Int), view(String), addons, alwaysOn, alwaysOnAgent(String), coach, orchestrator
}

enum CalmRailAgentTab: Equatable {
    case tasks, subagents, liveApp, logs
}

@MainActor enum CalmRailModel {
    static let readableColumnMaxWidth: CGFloat = 740

    static func cleanTitle(_ raw: String) -> String {
        raw.replacingOccurrences(of: #"^\s*\[(?:blocked|working|done|scheduled|queued)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive])
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func transferButtonLabel(for t: TaskItem) -> String? {
        t.isExternalSession ? "Transfer to Hive" : nil
    }

    static func transferDirection(for t: TaskItem) -> String? {
        t.isExternalSession ? "to_hive" : nil
    }

    struct RuntimeStatus: Equatable {
        enum Tone: Equatable { case running, waiting, alert, neutral }
        let label: String
        let location: String
        let isCloud: Bool
        let isRunning: Bool
        let iconName: String
        let tone: Tone
    }

    static func sessionRuntimeStatus(
        for item: TaskItem?,
        tasks: [TaskItem] = [],
        activeSubsCount: Int = 0,
        vmConnected: Bool = false
    ) -> RuntimeStatus {
        let all = item.map { t in tasks.contains(where: { $0.id == t.id }) ? tasks : [t] + tasks } ?? tasks
        let rawDev = all.lazy
            .map { $0.device.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty } ?? ""
        let low = rawDev.lowercased()
        let isExt = item?.isExternalSession ?? all.first?.isExternalSession ?? false

        let location: String
        let isCloud: Bool
        let iconName: String
        if isExt {
            isCloud = false
            if low.contains("mac") || low.contains("imac") {
                location = "Mac"; iconName = "laptopcomputer"
            } else if low.contains("win") || low.contains("this pc") {
                location = "Windows"; iconName = "desktopcomputer"
            } else if low.contains("phone") || low.contains("iphone") || low.contains("android") || low.contains("mobile") {
                location = "Mobile"; iconName = "iphone"
            } else {
                location = "Local"; iconName = "laptopcomputer"
            }
        } else if low.contains("cloud") || low == "vm" || low.hasPrefix("vm ") {
            isCloud = true
            iconName = "cloud"
            let hasArrow = rawDev.contains("→") || rawDev.contains("->")
            if hasArrow && (low.contains("mac") || low.contains("imac")) {
                location = "Cloud + Mac"
            } else if hasArrow && (low.contains("win") || low.contains("this pc")) {
                location = "Cloud + Windows"
            } else {
                location = "Cloud"
            }
        } else if low.contains("this mac") || low == "mac" || low.contains("macbook") || low.contains("imac") {
            isCloud = false; location = "Mac"; iconName = "laptopcomputer"
        } else if low.contains("this pc") || low.contains("windows") {
            isCloud = false; location = "Windows"; iconName = "desktopcomputer"
        } else if low.contains("local") {
            isCloud = false; location = "Local"; iconName = "laptopcomputer"
        } else if !rawDev.isEmpty {
            isCloud = false; location = "Local"; iconName = "laptopcomputer"
        } else if vmConnected {
            isCloud = true; location = "Cloud"; iconName = "cloud"
        } else {
            isCloud = false; location = ""; iconName = "laptopcomputer"
        }

        let hasWorking = all.contains { $0.status == "working" } || activeSubsCount > 0
        let hasError = all.contains { $0.status == "needs" && $0.effectiveNeedsIsError }
        let hasWaiting = all.contains { $0.status == "needs" }
        let hasQueued = all.contains { ["open", "queued", "waiting_on"].contains($0.status) }

        let verb: String
        let tone: RuntimeStatus.Tone
        if hasWorking {
            verb = "Running"; tone = .running
        } else if hasError {
            verb = "Needs attention"; tone = .alert
        } else if hasWaiting {
            verb = "Waiting"; tone = .waiting
        } else if hasQueued {
            verb = "Queued"; tone = .neutral
        } else {
            verb = "Idle"; tone = .neutral
        }

        let label: String
        if location.isEmpty {
            label = verb
        } else if location == "Local" {
            label = "\(verb) locally"
        } else if isCloud {
            label = "\(verb) in \(location)"
        } else {
            label = "\(verb) on \(location)"
        }
        return RuntimeStatus(
            label: label,
            location: location,
            isCloud: isCloud,
            isRunning: hasWorking,
            iconName: iconName,
            tone: tone
        )
    }

    static func canonicalProjectSlug(_ raw: String, projects: [ProjectItem]) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let low = trimmed.lowercased()
        let normPath = trimmed.hasSuffix("/") && trimmed.count > 1 ? String(trimmed.dropLast()) : trimmed
        if let hit = projects.first(where: { p in
            if p.slug.isEmpty { return false }
            if p.slug.lowercased() == low { return true }
            if !p.title.isEmpty && p.title.lowercased() == low { return true }
            let pp = p.path.trimmingCharacters(in: .whitespacesAndNewlines)
            let pNorm = pp.hasSuffix("/") && pp.count > 1 ? String(pp.dropLast()) : pp
            return !pNorm.isEmpty && pNorm.lowercased() == normPath.lowercased()
        }) {
            return hit.slug
        }
        return trimmed
    }

    static func stableSessionTitle(for list: [TaskItem], fallback: TaskItem? = nil) -> String {
        let chronological = list.sorted { $0.id < $1.id }
        for t in chronological {
            let st = cleanTitle(t.sessionTitle)
            if !st.isEmpty { return st }
        }
        if let fb = fallback {
            let st = cleanTitle(fb.sessionTitle)
            if !st.isEmpty { return st }
        }
        for t in chronological {
            let tt = cleanTitle(t.title)
            if !tt.isEmpty { return tt }
        }
        if let fb = fallback {
            let tt = cleanTitle(fb.title.isEmpty ? fb.displayTitle : fb.title)
            if !tt.isEmpty { return tt }
        }
        return "Agent session"
    }

    static func buildProjectAgents(_ rows: [TaskItem], projects: [ProjectItem] = []) -> (agents: [CalmRailAgentSession], ownerTasks: [TaskItem], taskCount: Int) {
        let ownerTasks = rows.filter(\.isOwnerTask).sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        let agentRows = rows.filter { !$0.isOwnerTask && !$0.isSubagentTask }
        var order: [String] = []
        var buckets: [String: [TaskItem]] = [:]
        for t in agentRows {
            let k = t.groupKey
            if buckets[k] == nil { order.append(k) }
            buckets[k, default: []].append(t)
        }
        var agents: [CalmRailAgentSession] = []
        for k in order {
            guard let rawList = buckets[k], !rawList.isEmpty else { continue }
            let list = IdeStore.sortPanelTasks(rawList)
            let rep = list.first { $0.status == "needs" } ?? list.first { $0.status == "working" } ?? list[0]
            let w = list.filter { $0.status == "needs" }.count
            let wk = list.filter { $0.status == "working" }.count
            let act = list.filter { activeAgentStatuses.contains($0.status) }.count
            let dn = list.filter { $0.status == "done" }.count
            let unrd = list.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let err = list.contains { $0.status == "needs" && $0.effectiveNeedsIsError }
            let view = list.contains { $0.hasView }
            let slug = canonicalProjectSlug(rep.project, projects: projects)
            let latest = list.reduce(rep.updated) { max($0, $1.updated) }
            agents.append(CalmRailAgentSession(
                id: k,
                title: stableSessionTitle(for: list, fallback: rep),
                harness: rep.harness,
                projectSlug: slug,
                representative: rep,
                tasks: list,
                waitingCount: w,
                workingCount: wk,
                activeCount: act,
                doneCount: dn,
                unreadDoneCount: unrd,
                hasError: err,
                hasView: view,
                latestUpdated: latest
            ))
        }
        agents.sort { a, b in
            let aw = a.waitingCount > 0 ? 0 : 1, bw = b.waitingCount > 0 ? 0 : 1
            if aw != bw { return aw < bw }
            let ar = a.workingCount > 0 ? 0 : 1, br = b.workingCount > 0 ? 0 : 1
            if ar != br { return ar < br }
            let aa = a.activeCount > 0 ? 0 : 1, ba = b.activeCount > 0 ? 0 : 1
            if aa != ba { return aa < ba }
            if a.latestUpdated != b.latestUpdated { return a.latestUpdated > b.latestUpdated }
            return a.title.lowercased() < b.title.lowercased()
        }
        var titleCounts: [String: Int] = [:]
        for ag in agents { titleCounts[ag.title.lowercased(), default: 0] += 1 }
        if titleCounts.values.contains(where: { $0 > 1 }) {
            var seenKey: [String: Int] = [:]
            agents = agents.map { ag in
                let lk = ag.title.lowercased()
                guard (titleCounts[lk] ?? 0) > 1 else { return ag }
                let stem = ag.title.hasSuffix(" Workspace") ? String(ag.title.dropLast(" Workspace".count)) : ag.title
                let tag = ag.harness.caseInsensitiveCompare(stem) == .orderedSame ? "Worker" : ag.harness
                let n = seenKey["\(lk)|\(tag)", default: 0] + 1
                seenKey["\(lk)|\(tag)"] = n
                let dis = n == 1 ? "\(stem) (\(tag))" : "\(stem) (\(tag) \(n))"
                return CalmRailAgentSession(id: ag.id, title: dis, harness: ag.harness, projectSlug: ag.projectSlug, representative: ag.representative, tasks: ag.tasks, waitingCount: ag.waitingCount, workingCount: ag.workingCount, activeCount: ag.activeCount, doneCount: ag.doneCount, unreadDoneCount: ag.unreadDoneCount, hasError: ag.hasError, hasView: ag.hasView, latestUpdated: ag.latestUpdated)
            }
        }
        return (agents, ownerTasks, agentRows.count + ownerTasks.count)
    }

    static func agentRowRightMeta(for agent: CalmRailAgentSession, now: Int64) -> (text: String, isException: Bool, isAlert: Bool) {
        if agent.waitingCount > 0 {
            let lbl = agent.hasError ? "Needs attention" : (agent.waitingCount == 1 ? "Waiting" : "\(agent.waitingCount) waiting")
            return (lbl, true, agent.hasError)
        }
        let n = agent.tasks.count
        let countLbl = "\(n) \(n == 1 ? "task" : "tasks")"
        if agent.workingCount > 0 {
            return ("Running, \(countLbl)", false, false)
        }
        let ago = agent.latestUpdated > 0 ? IdeStore.ago(now, agent.latestUpdated) : ""
        return (ago.isEmpty ? countLbl : "\(countLbl), \(ago)", false, false)
    }

    static func taskRowDotColor(for t: TaskItem) -> Color {
        if t.status == "needs" { return t.effectiveNeedsIsError ? Ink.alert : Ink.honey }
        if t.status == "working" { return Ink.muted }
        if t.status == "done" { return IdeStore.isPanelTaskUnread(t) ? Ink.good : Ink.strong }
        return Ink.strong
    }

    static func taskRowIsReadDone(_ t: TaskItem) -> Bool {
        t.status == "done" && !IdeStore.isPanelTaskUnread(t)
    }

    static func agentRowDotColor(for ag: CalmRailAgentSession) -> Color {
        if ag.waitingCount > 0 { return ag.hasError ? Ink.alert : Ink.honey }
        if ag.workingCount > 0 { return Ink.muted }
        if ag.unreadDoneCount > 0 { return Ink.good }
        return Ink.strong
    }

}

extension IdeStore {
    @discardableResult func transferSession(_ task: TaskItem) async -> Bool {
        guard task.id > 0, task.isExternalSession, let dir = CalmRailModel.transferDirection(for: task) else { return false }
        guard let res = await api("POST", "/api/sessions/\(task.id)/transfer", body: ["direction": dir, "target": "hive", "session_id": task.id], timeout: 30) as? [String: Any] else { return false }
        flash((res["message"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Transferred session to Hive")
        refreshState()
        refreshChat()
        return true
    }
}

struct CalmRailV5RootView: View {
    @ObservedObject var s: IdeStore
    @State var route: CalmRailRoute = .home
    @State var agentTab: CalmRailAgentTab = .tasks
    @State var agentTaskFilter = "all"
    @State var taskShowLiveApp = false
    @State var openedSubSteps: Set<Int> = []
    @State var projFilter = "active"
    @State var projQuery = ""
    @State var viewQuery = ""
    @State var showFullKB = false
    @State var addonsTab = 0
    @State var homeDayTab = 0
    @State var showQuietProj = false
    @State var showAllActive = false
    @State var addingOwner = false
    @State var ownerDraft = ""
    @State var expandedKey: String? = nil
    @State var showSettingsModal = false
    @State var overlayTaskId: Int? = nil
    @State var overlayShowLiveApp = false
    @State var transferringId: Int? = nil
    @State var keepUnreadIds: Set<Int> = []
    @State var markedReadVisitTaskId: Int? = nil
    @State var pendingQuote: (id: Int, text: String)?
    @State var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State var pendingAttachments: [PendingAttachmentItem] = []
    @State var focusToken = 0

    var projectsList: [CalmRailProjectSummary] { CalmRailModel.buildProjects(tasks: s.allTasks, projects: s.projects) }
    var viewsList: [CalmRailViewCollection] { CalmRailModel.buildViews(objects: s.objects, facts: s.facts, now: s.now) }
    var activeProjectSlug: String? {
        switch route {
        case .project(let sl): return sl
        case .agent(let key, let fid):
            let match = s.allTasks.first(where: { $0.groupKey == key }) ?? s.allTasks.first(where: { $0.id == fid }) ?? s.loadedTask
            guard let t = match else { return nil }
            return CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
        case .task(let tid):
            guard let t = s.allTasks.first(where: { $0.id == tid }) ?? s.loadedTask else { return nil }
            return CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
        default: return nil
        }
    }

    var sessionComposerTask: TaskItem? {
        if overlayTaskId != nil { return nil }
        switch route {
        case .project(let sl):
            guard CalmRailModel.isNamedProject(sl) else { return nil }
            return CalmRailModel.buildProjectLead(slug: sl, allTasks: s.allTasks, projects: s.projects).leadAgent?.representative
        case .agent(let key, let fid):
            let raw = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == key }
            let list = IdeStore.sortPanelTasks(raw)
            let fb = s.allTasks.first(where: { $0.id == fid && !$0.isOwnerTask }) ?? (s.loadedTask?.id == fid && s.loadedTask?.isOwnerTask == false ? s.loadedTask : nil) ?? s.task
            return list.first(where: { $0.id == fid }) ?? list.first(where: { $0.status == "needs" }) ?? list.first(where: { $0.status == "working" }) ?? list.first ?? fb
        case .task(let tid):
            guard let item = s.allTasks.first(where: { $0.id == tid }) ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task, !item.isOwnerTask else { return nil }
            return item
        default: return nil
        }
    }

    func markOpenedTaskReadIfNeeded(_ tid: Int) {
        guard markedReadVisitTaskId != tid, !keepUnreadIds.contains(tid) else { return }
        guard s.allTasks.contains(where: { $0.id == tid }) else { return }
        markedReadVisitTaskId = tid
        s.markPanelTaskReadImmediately(tid)
    }

    func openProject(_ slug: String) {
        closeTaskOverlay(restoreSession: false)
        projQuery = ""
        s.inspectedSubagent = nil
        let canon = CalmRailModel.canonicalProjectSlug(slug, projects: s.projects)
        if CalmRailModel.isNamedProject(canon) {
            route = .project(canon)
            agentTab = .tasks
            agentTaskFilter = "all"
            if let rep = CalmRailModel.buildProjectLead(slug: canon, allTasks: s.allTasks, projects: s.projects).leadAgent?.representative {
                s.open(task: rep.id)
                s.activeOutcomeTaskId = nil
                s.sessionTab = .tasks
                s.refreshChat()
            }
        } else {
            let p = projectsList.first(where: { $0.slug == canon })
            projFilter = (p?.activeCount ?? 0) > 0 ? "active" : ((p?.waitingCount ?? 0) > 0 ? "waiting" : "all")
            route = .project(canon)
        }
    }

    func openAgent(sessionKey: String, focusTaskId: Int, tab: CalmRailAgentTab = .tasks, inspectSub: SubagentItem? = nil) {
        closeTaskOverlay(restoreSession: false)
        route = .agent(sessionKey, focusTaskId)
        agentTab = tab
        agentTaskFilter = "all"
        if inspectSub == nil { s.inspectedSubagent = nil }
        s.open(task: focusTaskId)
        s.activeOutcomeTaskId = nil
        s.sessionTab = (tab == .logs ? .activity : (tab == .liveApp ? .workspace : .tasks))
        s.refreshChat()
        if let inspectSub { s.openSubagentHistory(inspectSub, parentTaskId: focusTaskId) }
    }

    func openTask(_ id: Int) {
        if let prevId = overlayTaskId, prevId != id {
            if markedReadVisitTaskId == prevId { markedReadVisitTaskId = nil }
            if let prev = s.allTasks.first(where: { $0.id == prevId }), IdeStore.shouldAutoMarkReadOnLeave(prev, keptUnread: keepUnreadIds) {
                s.markPanelTaskReadImmediately(prevId)
            }
        }
        keepUnreadIds.remove(id)
        if markedReadVisitTaskId == id { markedReadVisitTaskId = nil }
        overlayTaskId = id
        overlayShowLiveApp = false
        s.inspectedSubagent = nil
        s.open(task: id)
        s.activeOutcomeTaskId = id
        s.sessionTab = .tasks
        s.fetchTaskOutcome(id)
        markOpenedTaskReadIfNeeded(id)
    }

    func restoreUnderlyingSessionIfNeeded() {
        switch route {
        case .project(let sl) where CalmRailModel.isNamedProject(sl):
            guard let rep = CalmRailModel.buildProjectLead(slug: sl, allTasks: s.allTasks, projects: s.projects).leadAgent?.representative else { return }
            let cur = s.task
            let sameAgent = cur != nil && !cur!.isOwnerTask && (cur!.id == rep.id || (rep.agentId > 0 && cur!.agentId == rep.agentId))
            if !sameAgent {
                s.open(task: rep.id)
                s.activeOutcomeTaskId = nil
                s.sessionTab = (agentTab == .logs ? .activity : (agentTab == .liveApp ? .workspace : .tasks))
            }
        case .agent(let key, let fid):
            let cur = s.task
            if cur == nil || cur!.isOwnerTask || cur!.groupKey != key {
                s.open(task: fid)
                s.activeOutcomeTaskId = nil
                s.sessionTab = (agentTab == .logs ? .activity : (agentTab == .liveApp ? .workspace : .tasks))
            }
        default:
            break
        }
    }

    func closeTaskOverlay(restoreSession: Bool = true) {
        guard let prevId = overlayTaskId else { return }
        if markedReadVisitTaskId == prevId { markedReadVisitTaskId = nil }
        if let prev = s.allTasks.first(where: { $0.id == prevId }), IdeStore.shouldAutoMarkReadOnLeave(prev, keptUnread: keepUnreadIds) {
            s.markPanelTaskReadImmediately(prevId)
        }
        overlayTaskId = nil
        overlayShowLiveApp = false
        s.activeOutcomeTaskId = nil
        if restoreSession && s.inspectedSubagent == nil {
            restoreUnderlyingSessionIfNeeded()
        }
    }

    func openHome() { closeTaskOverlay(restoreSession: false); route = .home; s.inspectedSubagent = nil; s.openHive() }
    func closeSettings() { showSettingsModal = false; if [.devices, .accounts, .rules].contains(s.page) { s.page = .agents } }
    func addQuote(_ q: String) { let t = q.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; focusToken += 1; pendingQuote = (focusToken, t) }
    func addElement(_ r: WorkspaceElementRef) { focusToken += 1; pendingElement = (focusToken, r) }
    func addAttach(_ u: URL) { focusToken += 1; pendingAttachments.append(.init(id: focusToken, url: u)) }
    func runTransfer(_ t: TaskItem) { guard transferringId == nil else { return }; transferringId = t.id; Task { _ = await s.transferSession(t); transferringId = nil } }

    var body: some View {
        HStack(spacing: 0) {
            leftRail.frame(width: 232).background(Ink.side)
            Rectangle().fill(Ink.line).frame(width: 1)
            VStack(spacing: 0) {
                if !s.serverOnline || s.tccNotice || s.savedVmBackup != nil { ConnectionBanner(s: s).padding(.top, 10) }
                mainCanvas.frame(maxWidth: .infinity, maxHeight: .infinity)
                if let composerTask = sessionComposerTask {
                    let assoc: TaskItem? = { if case .task = route { return composerTask }; return nil }()
                    Composer(s: s, files: s.filesBinding(for: s.activeDraftKey), pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, fullWidth: false, sessionLevel: true, associatedTask: assoc)
                        .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.bg)
            .overlay(alignment: .bottomTrailing) {
                if !s.statusNote.isEmpty {
                    Text(s.statusNote)
                        .font(Ink.metaFont(.medium))
                        .foregroundStyle(Ink.text)
                        .lineLimit(2)
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.strong))
                        .padding(16)
                }
            }
        }
        .overlay {
            if showSettingsModal {
                ModalBackdrop(onDismiss: closeSettings) {
                    VStack(spacing: 0) {
                        HStack(spacing: 10) {
                            Text("Settings").font(Ink.subheadFont).foregroundStyle(Ink.text)
                            Spacer()
                            Button("Esc") { closeSettings() }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(mono(12)).foregroundStyle(Ink.muted)
                                .padding(.horizontal, 8).frame(height: 24)
                                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                        }.padding(.horizontal, 18).padding(.vertical, 12).background(Ink.card)
                        Hair()
                        DevicesPage(s: s)
                    }.frame(width: 940, height: 640).background(Ink.bg)
                }
            } else if let tid = overlayTaskId {
                TaskDetailOverlayCard(
                    tid: tid,
                    s: s,
                    showLiveApp: $overlayShowLiveApp,
                    pendingQuote: $pendingQuote,
                    pendingElement: $pendingElement,
                    pendingAttachments: $pendingAttachments,
                    focusToken: focusToken,
                    keptUnread: keepUnreadIds.contains(tid),
                    onClose: { closeTaskOverlay() },
                    onQuote: addQuote,
                    onPickElement: addElement,
                    onDropFile: addAttach,
                    onSelectTask: { openTask($0) },
                    onToggleKeepUnread: { item in
                        if keepUnreadIds.contains(item.id) { keepUnreadIds.remove(item.id) }
                        else { keepUnreadIds.insert(item.id); s.setTaskReviewed(item, reviewed: false) }
                    }
                )
            } else if case .task = route, let rawSub = s.inspectedSubagent {
                let liveSub = s.subagents.first(where: { $0.id == rawSub.id }) ?? rawSub
                ModalBackdrop(onDismiss: { s.inspectedSubagent = nil }) {
                    SubagentHistorySheet(sub: liveSub, s: s)
                        .frame(width: 720, height: 560)
                }
            }
        }
        .onAppear { syncFromStore() }
        .onChange(of: s.page) { _, _ in syncFromStore() }
        .onChange(of: route) { oldRoute, newRoute in
            if case .task(let oldId) = oldRoute {
                let same: Bool = { if case .task(let nid) = newRoute { return nid == oldId }; return false }()
                if !same {
                    if markedReadVisitTaskId == oldId { markedReadVisitTaskId = nil }
                    if let prev = s.allTasks.first(where: { $0.id == oldId }), IdeStore.shouldAutoMarkReadOnLeave(prev, keptUnread: keepUnreadIds) {
                        s.markPanelTaskReadImmediately(oldId)
                    }
                }
            }
            if case .task(let newId) = newRoute {
                let same: Bool = { if case .task(let oid) = oldRoute { return oid == newId }; return false }()
                if !same {
                    keepUnreadIds.remove(newId)
                    s.fetchTaskOutcome(newId)
                    markOpenedTaskReadIfNeeded(newId)
                }
            }
        }
        .onChange(of: s.tasks.count) { _, _ in
            if let tid = overlayTaskId { markOpenedTaskReadIfNeeded(tid) }
            else if case .task(let tid) = route { markOpenedTaskReadIfNeeded(tid) }
        }
        .onChange(of: s.inspectedSubagent?.id) { _, nextId in
            if nextId != nil && overlayTaskId != nil {
                closeTaskOverlay(restoreSession: false)
                agentTab = .subagents
            }
        }
        .onChange(of: s.selectedChat) { _, next in
            guard s.page == .chat, let tid = next else { return }
            if overlayTaskId == tid { return }
            let target = s.allTasks.first(where: { $0.id == tid }) ?? s.loadedTask
            if let t = target {
                let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
                if case .project(let cur) = route, CalmRailModel.isNamedProject(cur), cur == sl { return }
                if case .agent(let k, _) = route, t.groupKey == k { route = .agent(k, tid); return }
                if route == .home, !t.isOwnerTask {
                    if CalmRailModel.isNamedProject(sl) { route = .project(sl); agentTab = .tasks; return }
                    route = .agent(t.groupKey, tid); agentTab = .tasks; return
                }
            }
            if case .project(let cur) = route, CalmRailModel.isNamedProject(cur) { return }
            if case .agent(let k, _) = route, target == nil { route = .agent(k, tid); return }
            openTask(tid)
        }
    }

    func syncFromStore() {
        switch s.page {
        case .devices, .accounts, .rules:
            if s.page == .rules { s.settingsTab = "rules" } else if s.page == .accounts { s.settingsTab = "ai" }
            showSettingsModal = true
        case .apps:
            route = .addons
            if s.market == nil { s.searchMarket("") }
        case .coach:
            route = .coach
        case .knowledge:
            if case .view = route {} else { route = .view("knowledge") }
        case .chat:
            if s.viewingOrchestrator {
                route = .alwaysOnAgent("orchestrator")
            } else if let tid = s.selectedChat {
                if overlayTaskId == tid { return }
                if case .project(let sl) = route, CalmRailModel.isNamedProject(sl) { return }
                if case .agent(let k, _) = route {
                    let t = s.allTasks.first(where: { $0.id == tid })
                    if t == nil || t?.groupKey == k { route = .agent(k, tid); return }
                }
                if case .task(let cur) = route, cur == tid { return }
                if route == .home, let t = s.allTasks.first(where: { $0.id == tid }), !t.isOwnerTask {
                    let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
                    if CalmRailModel.isNamedProject(sl) { route = .project(sl); agentTab = .tasks }
                    else { route = .agent(t.groupKey, tid); agentTab = .tasks }
                } else {
                    openTask(tid)
                }
            } else {
                route = .home
            }
        case .agents:
            if case .task = route { route = .home }
            else if case .agent = route { route = .home }
            else if route == .coach || route == .orchestrator { route = .home }
            else if case .alwaysOnAgent = route { route = .home }
        }
    }

    var leftRail: some View {
        let projs = projectsList, views = viewsList
        let waitN = s.allTasks.filter { $0.status == "needs" && $0.status != "dropped" }.count
        return VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Button(action: openHome) {
                    HStack(spacing: 8) { Logo(size: 18); Text("Hive").font(Ink.subheadFont).foregroundStyle(Ink.text) }
                }.buttonStyle(HandPlain()).handCursor()
                Spacer()
                Button { s.searching = true } label: {
                    Text("⌘K").font(mono(12)).foregroundStyle(Ink.faint)
                        .padding(.horizontal, 7).frame(height: 24)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().keyboardShortcut("k").help("Search")
            }.padding(.horizontal, 6)

            VStack(spacing: 2) {
                railNav("Home", icon: "house", active: route == .home, meta: waitN > 0 ? "\(waitN)" : "", accent: waitN > 0) { openHome() }
                railNav("Add-ons", icon: "square.grid.2x2", active: route == .addons, meta: "\(s.apps.count)") {
                    route = .addons; s.activeAppSlug = nil; if s.market == nil { s.searchMarket("") }
                }
            }
            Hair()

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text("Projects").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                            Spacer()
                            Text("\(projs.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                        }.padding(.horizontal, 8).padding(.bottom, 2)
                        ForEach(showQuietProj ? projs : Array(projs.prefix(6))) { p in
                            let on = activeProjectSlug == p.slug && {
                                switch route {
                                case .project(let sl): return sl == p.slug
                                case .agent, .task: return true
                                default: return false
                                }
                            }()
                            let projMeta = p.activeCount > 0
                                ? "\(p.activeCount) active"
                                : (p.waitingCount > 0 ? "\(p.waitingCount) waiting" : (p.totalCount > 0 ? "\(p.totalCount)" : ""))
                            railItem(
                                p.label,
                                dot: p.waitingCount > 0 ? Ink.honey : (p.activeCount > 0 ? Ink.good : Ink.strong),
                                active: on,
                                meta: projMeta,
                                accent: p.waitingCount > 0 && p.activeCount == 0
                            ) { openProject(p.slug) }
                        }
                        if projs.count > 6 {
                            Button(showQuietProj ? "Hide quieter projects" : "Show \(projs.count - 6) more") { showQuietProj.toggle() }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                                .padding(.horizontal, 8).padding(.top, 2)
                        }
                    }

                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text("Views").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                            Spacer()
                            Text("\(views.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                        }.padding(.horizontal, 8).padding(.bottom, 2)
                        ForEach(views) { v in
                            railItem(v.label, dot: Ink.strong, active: route == .view(v.id), meta: "\(v.count)") {
                                viewQuery = ""; expandedKey = nil; showFullKB = false; route = .view(v.id)
                                if s.facts.isEmpty { s.show(.knowledge) }
                            }
                        }
                    }
                }
            }.scrollIndicators(.never)
            Hair()

            VStack(spacing: 2) {
                if s.ttsSpeaking {
                    Button { s.stopReadAloud() } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "stop.fill").font(.system(size: 11)).foregroundStyle(Ink.alert)
                            Text("Stop reading").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.alert)
                            Spacer(minLength: 4)
                            Text("Esc").font(mono(10)).foregroundStyle(Ink.alert.opacity(0.85))
                        }.padding(.horizontal, 9).frame(height: 31)
                            .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.alertLine))
                            .contentShape(RoundedRectangle(cornerRadius: 8))
                    }.buttonStyle(HandPlain()).handCursor().help("Stop reading aloud (Esc)")
                }
                if s.macUpdateNeedsRestart || s.macUpdateAvailable {
                    let restart = s.macUpdateNeedsRestart
                    Button { restart ? s.restartToApplyMacUpdate() : s.installMacApp() } label: {
                        HStack(spacing: 8) {
                            if s.macUpdateInstalling { Spinner() } else { Image(systemName: restart ? "arrow.clockwise.circle" : "arrow.down.circle").font(.system(size: 13)).foregroundStyle(Ink.honey) }
                            Text(restart ? "Restart to Update" : (s.macUpdateInstalling ? "Installing…" : "Install Update")).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.honey).lineLimit(1)
                            Spacer(minLength: 4)
                        }.padding(.horizontal, 9).frame(height: 31)
                            .background(Ink.honeyBg, in: RoundedRectangle(cornerRadius: 8))
                            .contentShape(RoundedRectangle(cornerRadius: 8))
                    }.buttonStyle(HandPlain()).handCursor().disabled(s.macUpdateInstalling)
                }
                if s.lifePlanner.mode != "off" {
                    railNav("Life Coach", icon: "calendar", active: route == .coach, meta: s.hasUnreadCoachReply ? "New" : "", accent: s.hasUnreadCoachReply) {
                        s.openCoach(); route = .coach
                    }
                }
                let alwaysOnActive: Bool = {
                    if route == .alwaysOn || route == .orchestrator { return true }
                    if case .alwaysOnAgent = route { return true }
                    return false
                }()
                railNav("Always-On", icon: "dot.radiowaves.left.and.right", active: alwaysOnActive, meta: "\(s.alwaysOnAgents.count)") { route = .alwaysOn }
                railNav("Settings", icon: "gearshape", active: showSettingsModal, meta: "⌘,") { showSettingsModal = true }
            }
        }.padding(.top, 38).padding(.horizontal, 12).padding(.bottom, 12)
    }

    func railNav(_ title: String, icon: String, active: Bool, meta: String, accent: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 9) {
                Image(systemName: icon).font(.system(size: 13, weight: .medium)).foregroundStyle(active ? Ink.honey : Ink.faint).frame(width: 16)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(active ? Ink.text : Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                if !meta.isEmpty { Text(meta).font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle((accent || active) ? Ink.honey : Ink.faint) }
            }.padding(.horizontal, 9).frame(height: 31).background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 8)).contentShape(RoundedRectangle(cornerRadius: 8))
        }.buttonStyle(HandPlain()).handCursor()
    }

    func railItem(_ title: String, dot: Color, active: Bool, meta: String, accent: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 8) {
                Circle().fill(dot).frame(width: 6, height: 6)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(active ? Ink.text : Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                if !meta.isEmpty { Text(meta).font(Ink.metaFont.monospacedDigit()).foregroundStyle(accent ? Ink.honey : Ink.faint) }
            }.padding(.horizontal, 9).frame(height: 29).background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 7)).contentShape(RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(HandPlain()).handCursor().help(title)
    }

    func zeroSubtitleRow(dot: Color? = nil, title: String, right: String, exception: Bool = false, alert: Bool = false, selected: Bool = false, dimmed: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 10) {
                if let dot { Circle().fill(dot).frame(width: 6, height: 6) }
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(selected ? Ink.honey : (dimmed ? Ink.muted : Ink.text)).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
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
            }.padding(.horizontal, 14).frame(minHeight: 42).background(selected ? Ink.on.opacity(0.65) : Color.clear).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(title)
    }

    func runtimeStatusBadge(_ rt: CalmRailModel.RuntimeStatus) -> some View {
        let fg: Color = rt.tone == .running ? Ink.good : (rt.tone == .waiting ? Ink.honey : (rt.tone == .alert ? Ink.alert : Ink.muted))
        let bg: Color = rt.tone == .running ? Ink.goodBg : (rt.tone == .waiting ? Ink.honeyBg : (rt.tone == .alert ? Ink.alertBg : Ink.card))
        let border: Color = rt.tone == .alert ? Ink.alertLine : (rt.tone == .neutral ? Ink.line : fg.opacity(0.28))
        return HStack(spacing: 5) {
            if rt.tone != .neutral {
                Circle().fill(fg).frame(width: 5.5, height: 5.5)
            }
            Image(systemName: rt.iconName).font(.system(size: 10.5, weight: .medium))
            Text(rt.label).font(Ink.metaFont(.medium)).lineLimit(1)
        }
        .foregroundStyle(fg)
        .padding(.horizontal, 8)
        .frame(height: 22)
        .background(bg, in: Capsule())
        .overlay(Capsule().strokeBorder(border))
        .fixedSize()
    }

    @ViewBuilder func transferButton(for t: TaskItem) -> some View {
        if let label = CalmRailModel.transferButtonLabel(for: t) {
            let busy = transferringId == t.id
            Button { runTransfer(t) } label: {
                HStack(spacing: 5) {
                    if busy { Spinner() } else { Image(systemName: "arrow.down.left.circle").font(.system(size: 11.5, weight: .medium)) }
                    Text(label).font(Ink.metaFont(.medium))
                }.foregroundStyle(Ink.text).padding(.horizontal, 10).frame(height: 28)
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 7))
                    .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.strong))
                    .contentShape(RoundedRectangle(cornerRadius: 7))
            }.buttonStyle(HandPlain()).handCursor().disabled(busy).fixedSize()
        }
    }

    func centeredCanvas<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) { content() }
                .frame(maxWidth: CalmRailModel.readableColumnMaxWidth, alignment: .leading)
                .padding(.horizontal, 28).padding(.top, 26).padding(.bottom, 56)
                .frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
    }

    @ViewBuilder var mainCanvas: some View {
        switch route {
        case .home: homeCanvas
        case .project(let sl): projectCanvas(slug: sl)
        case .agent(let key, let fid): agentCanvas(sessionKey: key, focusTaskId: fid)
        case .task(let tid): taskCanvas(tid: tid)
        case .view(let vid): viewCanvas(vid: vid)
        case .addons: addonsCanvas
        case .alwaysOn: alwaysOnCanvas
        case .alwaysOnAgent(let aid): alwaysOnAgentCanvas(id: aid)
        case .coach:
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    Text("Life Coach").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                    Spacer()
                    HStack(spacing: 2) {
                        tabButton("Workspace", on: s.coachTab == .workspace) { s.coachTab = .workspace }
                        Button { s.coachTab = .activity; s.markCoachReplySeen() } label: {
                            HStack(spacing: 5) {
                                Text("Logs").font(Ink.bodyFont(.medium)).foregroundStyle(s.coachTab == .activity ? Ink.text : Ink.muted)
                                if s.hasUnreadCoachReply && s.coachTab != .activity { Circle().fill(Ink.honey).frame(width: 6, height: 6) }
                            }.padding(.horizontal, 10).frame(height: 28)
                                .background(s.coachTab == .activity ? Ink.on : Color.clear, in: Capsule())
                                .contentShape(Capsule())
                        }.buttonStyle(HandPlain()).handCursor().fixedSize()
                    }.padding(3).background(Ink.card, in: Capsule()).fixedSize()
                }.padding(.horizontal, 24).frame(height: 48)
                Hair()
                CoachPage(s: s)
            }
        case .orchestrator:
            alwaysOnAgentCanvas(id: "orchestrator")
        }
    }


    @ViewBuilder func projectCanvas(slug: String) -> some View {
        let canon = CalmRailModel.canonicalProjectSlug(slug, projects: s.projects)
        if CalmRailModel.isNamedProject(canon) {
            projectLeadCanvas(slug: canon)
        } else {
            generalProjectCanvas(canon: canon)
        }
    }

    func projectLeadCanvas(slug: String) -> some View {
        let lead = CalmRailModel.buildProjectLead(slug: slug, allTasks: s.allTasks, projects: s.projects, liveSubagents: s.subagents)
        let rep = lead.leadAgent?.representative
        return agentSessionBody(
            agentTitle: lead.leadAgent?.title ?? lead.label,
            projSlug: lead.slug,
            projLabel: lead.label,
            isNamedProjectLead: true,
            item: rep,
            sessTasks: lead.leadAgent?.tasks ?? [],
            ownerTasks: lead.ownerTasks,
            sortedSubs: lead.secondarySubagents
        )
    }

    func generalProjectCanvas(canon: String) -> some View {
        let label = CalmRailModel.projectLabel(for: canon, projects: s.projects)
        let all = s.allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs")
                && CalmRailModel.canonicalProjectSlug($0.project, projects: s.projects) == canon
        }.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        let builtAll = CalmRailModel.buildProjectAgents(all, projects: s.projects)
        let waitingAgents = builtAll.agents.filter { $0.waitingCount > 0 }
        let activeAgents = builtAll.agents.filter { $0.activeCount > 0 }
        let doneAgents = builtAll.agents.filter { $0.activeCount == 0 && $0.waitingCount == 0 && $0.doneCount > 0 }
        let baseAgents = projFilter == "waiting" ? waitingAgents : (projFilter == "active" ? activeAgents : (projFilter == "done" ? doneAgents : builtAll.agents))
        let q = projQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shownAgents = q.isEmpty ? baseAgents : baseAgents.filter { ag in
            ag.title.lowercased().contains(q) || ag.harness.lowercased().contains(q)
                || ag.tasks.contains { "\($0.title) \($0.displayTitle) #\($0.id)".lowercased().contains(q) }
        }
        let filteredOwner = builtAll.ownerTasks.filter { ot in
            let matchesFilter = projFilter == "all" || (projFilter == "done" ? ot.status == "done" : (projFilter == "waiting" ? ot.status == "needs" : ot.status != "done"))
            let matchesQ = q.isEmpty || "\(ot.title) #\(ot.id)".lowercased().contains(q)
            return matchesFilter && matchesQ
        }
        let shownTaskCount = shownAgents.reduce(0) { $0 + $1.tasks.count } + filteredOwner.count
        let summaryText = (shownAgents.isEmpty && filteredOwner.isEmpty) ? "No agents or tasks" : "\(shownAgents.count) \(shownAgents.count == 1 ? "agent" : "agents"), \(shownTaskCount) \(shownTaskCount == 1 ? "task" : "tasks")"
        return VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(label).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                Spacer(minLength: 8)
                HStack(spacing: 4) {
                    filterPill("Active (\(activeAgents.count))", active: projFilter == "active") { projFilter = "active" }
                    filterPill("Waiting (\(waitingAgents.count))", active: projFilter == "waiting") { projFilter = "waiting" }
                    filterPill("Completed (\(doneAgents.count))", active: projFilter == "done") { projFilter = "done" }
                    filterPill("All (\(builtAll.agents.count))", active: projFilter == "all") { projFilter = "all" }
                }
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            centeredCanvas {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(label).font(Ink.titleFont).foregroundStyle(Ink.text)
                        Text(summaryText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    FilterField(prompt: "Filter \(label)…", text: $projQuery)
                }
                if shownAgents.isEmpty && filteredOwner.isEmpty {
                    Card { Text("No agents in this filter.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                } else {
                    if !shownAgents.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("Agents").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                Text("\(shownAgents.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                            Card {
                                ForEach(Array(shownAgents.enumerated()), id: \.element.id) { idx, ag in
                                    if idx > 0 { Hair() }
                                    let rm = CalmRailModel.agentRowRightMeta(for: ag, now: s.now)
                                    zeroSubtitleRow(
                                        dot: CalmRailModel.agentRowDotColor(for: ag),
                                        title: ag.title,
                                        right: rm.text,
                                        exception: rm.isException,
                                        alert: rm.isAlert
                                    ) { openAgent(sessionKey: ag.id, focusTaskId: ag.representative.id) }
                                }
                            }
                        }
                    }
                    if !filteredOwner.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("Your tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                Text("\(filteredOwner.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                            Card {
                                ForEach(Array(filteredOwner.enumerated()), id: \.element.id) { idx, ot in
                                    if idx > 0 { Hair() }
                                    let m = CalmRailModel.rowMeta(for: ot, now: s.now)
                                    zeroSubtitleRow(dot: CalmRailModel.taskRowDotColor(for: ot), title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert, dimmed: CalmRailModel.taskRowIsReadDone(ot)) { openTask(ot.id) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    func agentCanvas(sessionKey: String, focusTaskId: Int) -> some View {
        let rawTasks = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == sessionKey }
        let sessTasks = IdeStore.sortPanelTasks(rawTasks)
        let fallback = s.allTasks.first(where: { $0.id == focusTaskId && !$0.isOwnerTask }) ?? (s.loadedTask?.id == focusTaskId && s.loadedTask?.isOwnerTask == false ? s.loadedTask : nil) ?? s.task
        let item = sessTasks.first(where: { $0.id == focusTaskId }) ?? sessTasks.first(where: { $0.status == "needs" }) ?? sessTasks.first(where: { $0.status == "working" }) ?? sessTasks.first ?? fallback
        let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
        let projLabel = CalmRailModel.projectLabel(for: slug, projects: s.projects)
        let agentTitle = CalmRailModel.stableSessionTitle(for: sessTasks, fallback: item)
        return agentSessionBody(
            agentTitle: agentTitle,
            projSlug: slug,
            projLabel: projLabel,
            isNamedProjectLead: CalmRailModel.isNamedProject(slug),
            item: item,
            sessTasks: sessTasks,
            ownerTasks: [],
            sortedSubs: SubagentItem.sorted(s.subagents)
        )
    }

    func agentSessionBody(
        agentTitle: String,
        projSlug slug: String,
        projLabel: String,
        isNamedProjectLead: Bool,
        item: TaskItem?,
        sessTasks: [TaskItem],
        ownerTasks: [TaskItem],
        sortedSubs: [SubagentItem]
    ) -> some View {
        let activeSubs = sortedSubs.filter(\.isWorking)
        let liveTask = sessTasks.first { $0.hasView } ?? (item?.hasView == true ? item : nil)
        let activeTasks = sessTasks.filter { CalmRailModel.activeAgentStatuses.contains($0.status) }
        let waitingTasks = sessTasks.filter { $0.status == "needs" }
        let doneTasks = sessTasks.filter { $0.status == "done" }
        let visibleTasks = sessTasks.count <= 8 ? sessTasks : (agentTaskFilter == "waiting" ? waitingTasks : (agentTaskFilter == "active" ? activeTasks : (agentTaskFilter == "done" ? doneTasks : sessTasks)))
        let openOwners = ownerTasks.filter { $0.status != "done" }
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                if isNamedProjectLead {
                    Text(projLabel).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.tail).help(projLabel)
                } else {
                    Button(projLabel) { openProject(slug) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    Text(agentTitle).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.tail).help(agentTitle)
                }
                Spacer(minLength: 8)
                if let item {
                    HStack(spacing: 2) {
                        tabButton("Tasks", on: agentTab == .tasks) { agentTab = .tasks; s.sessionTab = .tasks; s.inspectedSubagent = nil }
                        if !sortedSubs.isEmpty || agentTab == .subagents {
                            tabButton(activeSubs.isEmpty ? "Subagents (\(sortedSubs.count))" : "Subagents (\(activeSubs.count) active)", on: agentTab == .subagents) {
                                agentTab = .subagents
                                s.inspectedSubagent = nil
                            }
                        }
                        if liveTask != nil {
                            tabButton("Live App", on: agentTab == .liveApp) { agentTab = .liveApp; s.sessionTab = .workspace }
                        }
                        tabButton("Logs", on: agentTab == .logs) { s.focusLogId = 0; agentTab = .logs; s.sessionTab = .activity; s.refreshChat() }
                    }.padding(3).background(Ink.card, in: Capsule())
                    transferButton(for: item)
                    OverflowMenuButton(help: "Session actions") { close in
                        if item.status == "working" || item.status == "open" {
                            DarkPopoverRow(title: "Pause", icon: "pause") { close(); s.pauseTask(item.id) }
                        } else if item.status == "idle" {
                            DarkPopoverRow(title: "Resume", icon: "play") { close(); s.resumeTask(item.id) }
                        }
                        DarkPopoverRow(title: item.pinned ? "Unpin from Home" : "Pin to Home", icon: item.pinned ? "pin.slash" : "pin") { close(); s.setPinned(item, pinned: !item.pinned) }
                        DarkPopoverRow(title: "Rename session…", icon: "pencil") { close(); s.promptRenameTask(item, currentTitle: agentTitle) }
                        DarkPopoverRow(title: "Stage in Life Coach", icon: "calendar.badge.plus") { close(); s.stageThoughtToCoach(item) }
                        if s.vmConnected {
                            Hair().padding(.vertical, 2)
                            DarkPopoverRow(title: "Run Local on Mac", icon: "laptopcomputer") { close(); s.handoffSession(taskId: item.id, target: "mac") }
                            DarkPopoverRow(title: "Hand off to Cloud VM", icon: "cloud") { close(); s.handoffSession(taskId: item.id, target: "vm") }
                        }
                        if let rawPath = s.projects.first(where: { $0.slug == slug && !$0.path.isEmpty })?.path {
                            let path = IdeStore.resolveLocalPath(rawPath, slug: slug)
                            if !path.isEmpty {
                                Hair().padding(.vertical, 2)
                                DarkPopoverRow(title: "Open Folder", icon: "folder") { close(); NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
                            }
                        }
                        if item.status != "dropped" {
                            Hair().padding(.vertical, 2)
                            DarkPopoverRow(title: "Retire session…", icon: "archivebox", destructive: true) { close(); s.retireTask(item.id, title: agentTitle) }
                        }
                    }
                }
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if let item {
                if agentTab == .logs {
                    ChatHistoryDropHost(s: s, onQuote: addQuote, attach: addAttach, failed: { s.statusNote = "Couldn't read dropped picture" })
                } else if agentTab == .liveApp, let liveTask {
                    ObjectiveDashboardView(t: liveTask, onQuote: addQuote, onPickElement: addElement, onDropFile: addAttach, s: s).id(liveTask.id)
                } else if agentTab == .subagents {
                    if let rawSub = s.inspectedSubagent {
                        let sub = sortedSubs.first(where: { $0.id == rawSub.id }) ?? rawSub
                        let isErr = sub.status == "error" || sub.status == "failed"
                        let isWait = !isErr && sub.status == "needs"
                        let modelMeta = [sub.model, sub.effort].filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: ", ")
                        VStack(spacing: 0) {
                            HStack(spacing: 10) {
                                Button { s.inspectedSubagent = nil } label: {
                                    HStack(spacing: 4) {
                                        Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                                        Text("Subagents").font(Ink.metaFont(.medium))
                                    }.foregroundStyle(Ink.muted).contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor()
                                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                if sub.isWorking { Spinner() }
                                Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                                if isErr { Tag(text: "Error", color: Ink.alert, fill: Ink.alertBg).fixedSize() }
                                else if isWait { Tag(text: "Waiting", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                                if !modelMeta.isEmpty { Text(modelMeta).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).fixedSize() }
                                Spacer(minLength: 8)
                                Button { s.refreshInspectedSubagent() } label: {
                                    HStack(spacing: 5) {
                                        Image(systemName: "arrow.clockwise").font(.system(size: 11))
                                        Text("Refresh").font(Ink.metaFont(.medium))
                                    }.foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28)
                                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 7))
                                        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                                }.buttonStyle(HandPlain()).handCursor().help("Refresh subagent transcript")
                            }.padding(.horizontal, 24).frame(height: 44)
                            Hair()
                            SubagentHistoryBody(sub: sub, s: s, opened: $openedSubSteps)
                                .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 48).frame(maxWidth: .infinity)
                        }
                    } else {
                        centeredCanvas {
                            HStack(alignment: .firstTextBaseline) {
                                Text("Subagents").font(Ink.titleFont).foregroundStyle(Ink.text)
                                Spacer()
                                Text(activeSubs.isEmpty ? "\(sortedSubs.count) total" : "\(activeSubs.count) running, \(sortedSubs.count) total")
                                    .font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                            Card {
                                if sortedSubs.isEmpty {
                                    Text("No subagents in this session.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                                }
                                ForEach(Array(sortedSubs.enumerated()), id: \.element.id) { idx, sub in
                                    if idx > 0 { Hair() }
                                    subagentRow(sub) { s.openSubagentHistory(sub, parentTaskId: item.id) }
                                }
                            }
                        }
                    }
                } else {
                    centeredCanvas {
                        let rt = CalmRailModel.sessionRuntimeStatus(for: item, tasks: sessTasks, activeSubsCount: activeSubs.count, vmConnected: s.vmConnected)
                        VStack(alignment: .leading, spacing: 6) {
                            Text(agentTitle).font(Ink.titleFont).foregroundStyle(Ink.text).textSelection(.enabled)
                            let parts = [
                                item.harness,
                                "\(sessTasks.count) \(sessTasks.count == 1 ? "task" : "tasks")",
                                waitingTasks.isEmpty ? "" : "\(waitingTasks.count) waiting",
                                activeSubs.isEmpty ? "" : "\(activeSubs.count) running \(activeSubs.count == 1 ? "subagent" : "subagents")",
                            ].filter { !$0.isEmpty }
                            HStack(spacing: 8) {
                                runtimeStatusBadge(rt)
                                Text(parts.joined(separator: ", ")).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                        }
                        if !activeSubs.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text("Running subagents").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                    Spacer()
                                    Button("View all (\(sortedSubs.count))") { agentTab = .subagents }
                                        .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                                }
                                Card {
                                    ForEach(Array(activeSubs.enumerated()), id: \.element.id) { idx, sub in
                                        if idx > 0 { Hair() }
                                        subagentRow(sub) { agentTab = .subagents; s.openSubagentHistory(sub, parentTaskId: item.id) }
                                    }
                                }
                            }
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 8) {
                                Text("Tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                if sessTasks.count > 8 {
                                    HStack(spacing: 4) {
                                        filterPill("All (\(sessTasks.count))", active: agentTaskFilter == "all") { agentTaskFilter = "all" }
                                        filterPill("Active (\(activeTasks.count))", active: agentTaskFilter == "active") { agentTaskFilter = "active" }
                                        filterPill("Waiting (\(waitingTasks.count))", active: agentTaskFilter == "waiting") { agentTaskFilter = "waiting" }
                                        filterPill("Done (\(doneTasks.count))", active: agentTaskFilter == "done") { agentTaskFilter = "done" }
                                    }
                                } else {
                                    Text("\(sessTasks.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                }
                            }
                            Card {
                                if visibleTasks.isEmpty {
                                    Text("No tasks in this filter.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                                }
                                ForEach(Array(visibleTasks.enumerated()), id: \.element.id) { idx, st in
                                    if idx > 0 { Hair() }
                                    let m = CalmRailModel.rowMeta(for: st, now: s.now)
                                    zeroSubtitleRow(
                                        dot: CalmRailModel.taskRowDotColor(for: st),
                                        title: m.title,
                                        right: m.rightText,
                                        exception: m.isException,
                                        alert: m.isAlert,
                                        dimmed: CalmRailModel.taskRowIsReadDone(st)
                                    ) { openTask(st.id) }
                                }
                            }
                        }
                        if !openOwners.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text("Your tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                    Spacer()
                                    Text("\(openOwners.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                }
                                Card {
                                    ForEach(Array(openOwners.enumerated()), id: \.element.id) { idx, ot in
                                        if idx > 0 { Hair() }
                                        HStack(spacing: 10) {
                                            Button { s.completeOwnerTask(ot) } label: {
                                                Image(systemName: "circle").font(.system(size: 14)).foregroundStyle(Ink.muted)
                                            }.buttonStyle(HandPlain()).handCursor().help("Mark complete")
                                            Button { openTask(ot.id) } label: {
                                                HStack(spacing: 8) {
                                                    Text(CalmRailModel.cleanTitle(ot.title)).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                                    if ot.estimatedMins > 0 {
                                                        Text("\(ot.estimatedMins)m").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                                    }
                                                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                                }.contentShape(Rectangle())
                                            }.buttonStyle(HandPlain()).handCursor()
                                        }.padding(.horizontal, 14).frame(minHeight: 42)
                                    }
                                }
                            }
                        }
                        if activeSubs.isEmpty && !sortedSubs.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                HStack {
                                    Text("Subagents").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                    Spacer()
                                    Text("\(sortedSubs.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                }
                                Card {
                                    ForEach(Array(sortedSubs.prefix(5).enumerated()), id: \.element.id) { idx, sub in
                                        if idx > 0 { Hair() }
                                        subagentRow(sub) { agentTab = .subagents; s.openSubagentHistory(sub, parentTaskId: item.id) }
                                    }
                                }
                                if sortedSubs.count > 5 {
                                    Button("Show all \(sortedSubs.count) subagents") { agentTab = .subagents }
                                        .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                                }
                            }
                        }
                    }
                }
            } else if isNamedProjectLead {
                centeredCanvas {
                    let rt = CalmRailModel.sessionRuntimeStatus(for: nil, tasks: [], activeSubsCount: 0, vmConnected: s.vmConnected)
                    VStack(alignment: .leading, spacing: 6) {
                        Text(projLabel).font(Ink.titleFont).foregroundStyle(Ink.text)
                        HStack(spacing: 8) {
                            if !rt.location.isEmpty { runtimeStatusBadge(rt) }
                            Text("Lead agent").font(Ink.metaFont).foregroundStyle(Ink.faint)
                        }
                    }
                    Card {
                        Text("No agent tasks in \(projLabel) yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                    }
                    if !openOwners.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("Your tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                Text("\(openOwners.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                            Card {
                                ForEach(Array(openOwners.enumerated()), id: \.element.id) { idx, ot in
                                    if idx > 0 { Hair() }
                                    let m = CalmRailModel.rowMeta(for: ot, now: s.now)
                                    zeroSubtitleRow(dot: Ink.strong, title: m.title, right: m.rightText) { openTask(ot.id) }
                                }
                            }
                        }
                    }
                }
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading agent session…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    func subagentRow(_ sub: SubagentItem, tap: @escaping () -> Void) -> some View {
        let isErr = sub.status == "error" || sub.status == "failed"
        let isWait = !isErr && sub.status == "needs"
        let rightText = isErr ? "Error" : (isWait ? "Waiting" : (sub.isWorking ? "Running" : (sub.updated > 0 ? IdeStore.ago(s.now, sub.updated) : "Done")))
        let modelMeta = [sub.model, sub.effort].filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: ", ")
        return Button(action: tap) {
            HStack(spacing: 10) {
                if sub.isWorking { Spinner() }
                else { Circle().fill(isErr ? Ink.alert : (isWait ? Ink.honey : Ink.strong)).frame(width: 6, height: 6) }
                Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                if !modelMeta.isEmpty {
                    Text(modelMeta).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).fixedSize()
                }
                if isErr || isWait {
                    Text(rightText).font(Ink.metaFont(.medium)).foregroundStyle(isErr ? Ink.alert : Ink.honey)
                        .padding(.horizontal, 8).frame(height: 22)
                        .background(isErr ? Ink.alertBg : Ink.honeyBg, in: RoundedRectangle(cornerRadius: 6)).fixedSize()
                } else {
                    Text(rightText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(sub.isWorking ? Ink.honey : Ink.faint).lineLimit(1).fixedSize()
                }
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
            }.padding(.horizontal, 14).frame(minHeight: 42).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(sub.liveLine.isEmpty ? (sub.name.isEmpty ? "Subagent" : sub.name) : "\(sub.name): \(sub.liveLine)")
    }

    func taskCanvas(tid: Int) -> some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
        let projLabel = CalmRailModel.projectLabel(for: slug, projects: s.projects)
        let rawSessTasks = item.map { t in s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey } } ?? []
        let sessTasks = IdeStore.sortPanelTasks(rawSessTasks)
        let crumbTitle = item.map { CalmRailModel.cleanTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? "Task"
        let agentSessionKey = item?.groupKey ?? ""
        let agentSessionTitle = CalmRailModel.stableSessionTitle(for: sessTasks, fallback: item)
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Button(projLabel) { route = .project(slug) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                if let item, !item.isOwnerTask, !agentSessionKey.isEmpty {
                    Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    Button(agentSessionTitle) { openAgent(sessionKey: agentSessionKey, focusTaskId: item.id) }
                        .buttonStyle(HandPlain()).handCursor()
                        .font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                        .lineLimit(1).truncationMode(.tail).frame(maxWidth: 220, alignment: .leading)
                        .help("Back to agent session: \(agentSessionTitle)")
                }
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(crumbTitle).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.tail).help(crumbTitle)
                Spacer(minLength: 8)
                if let item, item.hasView {
                    HStack(spacing: 2) {
                        tabButton("Task", on: !taskShowLiveApp) { taskShowLiveApp = false }
                        tabButton("Live App", on: taskShowLiveApp) { taskShowLiveApp = true }
                    }.padding(3).background(Ink.card, in: Capsule())
                }
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if let item {
                if item.hasView && taskShowLiveApp {
                    ObjectiveDashboardView(t: item, onQuote: addQuote, onPickElement: addElement, onDropFile: addAttach, s: s).id(item.id)
                } else {
                    TaskOutcomeWorkspaceView(
                        item: item,
                        sessionTasks: sessTasks,
                        keptUnread: keepUnreadIds.contains(item.id),
                        centeredMaxWidth: CalmRailModel.readableColumnMaxWidth,
                        showInlineDecisionSubmit: true,
                        s: s,
                        onQuote: addQuote,
                        onSelectTask: { openTask($0) },
                        onToggleKeepUnread: {
                            if keepUnreadIds.contains(item.id) { keepUnreadIds.remove(item.id) }
                            else { keepUnreadIds.insert(item.id); s.setTaskReviewed(item, reviewed: false) }
                        }
                    ).id(item.id)
                }
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }


    func openAlwaysOnAgent(_ a: AlwaysOnAgent) {
        closeTaskOverlay(restoreSession: false)
        if a.id == "orchestrator" { s.openOrchestrator() }
        route = .alwaysOnAgent(a.id)
    }

}
