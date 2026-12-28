import AppKit
import Foundation
import SwiftUI

enum CalmRailRoute: Equatable {
    case home, project(String), agent(String, Int), task(Int), view(String), addons, alwaysOn, alwaysOnAgent(String), orchestrator
}

enum CalmRailAgentTab: Equatable {
    case tasks, logs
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

    static func buildProjectAgents(_ rows: [TaskItem], projects: [ProjectItem] = []) -> (agents: [CalmRailAgentSession], taskCount: Int) {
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
            let rep = list.first { $0.countsAsWaiting } ?? list.first { $0.status == "working" } ?? list[0]
            let w = list.filter { $0.countsAsWaiting }.count
            let wk = list.filter { $0.status == "working" }.count
            let act = list.filter { activeAgentStatuses.contains($0.status) }.count
            let dn = list.filter { $0.status == "done" }.count
            let unrd = list.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let err = list.contains { $0.status == "needs" && !$0.isPausedNonOwner && $0.effectiveNeedsIsError }
            let view = list.contains { $0.hasView }
            let slug = canonicalProjectSlug(rep.project, projects: projects)
            let latest = list.reduce(rep.updated) { max($0, $1.updated) }
            let lastOutcomeAt = list.reduce(Int64(0)) { max($0, $1.effectiveOutcomeAt) }
            let createdAt = list.compactMap { $0.at > 0 ? $0.at : nil }.min() ?? 0
            agents.append(CalmRailAgentSession(
                id: k, title: stableSessionTitle(for: list, fallback: rep), harness: rep.harness, projectSlug: slug,
                representative: rep, tasks: list, waitingCount: w, workingCount: wk, activeCount: act, doneCount: dn,
                unreadDoneCount: unrd, hasError: err, hasView: view, latestUpdated: latest, lastOutcomeAt: lastOutcomeAt, createdAt: createdAt
            ))
        }
        agents.sort {
            (-$0.lastOutcomeAt, -$0.createdAt, $0.title.lowercased())
                < (-$1.lastOutcomeAt, -$1.createdAt, $1.title.lowercased())
        }
        let isGenericTitle: (String) -> Bool = { s in let l = s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); return l.isEmpty || l == "agent session" }
        var titleCounts: [String: Int] = [:]
        for ag in agents where !isGenericTitle(ag.title) { titleCounts["\(ag.projectSlug.lowercased())|\(ag.title.lowercased())", default: 0] += 1 }
        if titleCounts.values.contains(where: { $0 > 1 }) {
            var seenKey: [String: Int] = [:]
            agents = agents.map { ag in
                guard !isGenericTitle(ag.title) else { return ag }
                let lk = "\(ag.projectSlug.lowercased())|\(ag.title.lowercased())"
                guard (titleCounts[lk] ?? 0) > 1 else { return ag }
                let stem = ag.title.hasSuffix(" Workspace") ? String(ag.title.dropLast(" Workspace".count)) : ag.title
                let tag = ag.harness.caseInsensitiveCompare(stem) == .orderedSame ? "Worker" : ag.harness
                let n = seenKey["\(lk)|\(tag)", default: 0] + 1
                seenKey["\(lk)|\(tag)"] = n
                let dis = n == 1 ? "\(stem) (\(tag))" : "\(stem) (\(tag) \(n))"
                return CalmRailAgentSession(id: ag.id, title: dis, harness: ag.harness, projectSlug: ag.projectSlug, representative: ag.representative, tasks: ag.tasks, waitingCount: ag.waitingCount, workingCount: ag.workingCount, activeCount: ag.activeCount, doneCount: ag.doneCount, unreadDoneCount: ag.unreadDoneCount, hasError: ag.hasError, hasView: ag.hasView, latestUpdated: ag.latestUpdated, lastOutcomeAt: ag.lastOutcomeAt, createdAt: ag.createdAt)
            }
        }
        return (agents, agentRows.count)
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

    static func taskRowIsReadDone(_ t: TaskItem) -> Bool { isTaskDone(t) && !isTaskUnreadDone(t) }
    static func agentStatusGlyph(for ag: CalmRailAgentSession) -> TaskStatusGlyph {
        ag.hasError ? .error : (ag.waitingCount > 0 ? .waiting : (ag.workingCount > 0 ? .running : (ag.unreadDoneCount > 0 ? .unreadDone : (ag.doneCount > 0 ? .readDone : .idle))))
    }
    static let homeReadyToReviewCap = 6
    static func homeReadyToReviewTasks(from allTasks: [TaskItem], projects: [ProjectItem]) -> [TaskItem] {
        allTasks.filter {
            isTaskUnreadDone($0) && !$0.isSubagentTask
                && !isSecondaryProjectSubagent($0, projects: projects) && !$0.isBackgroundService && !$0.isOwnerTask
        }.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
    }
    static func homeReadyToReviewRightText(for t: TaskItem, now: Int64, projects: [ProjectItem]) -> String {
        let proj = projectLabel(for: t.project, projects: projects)
        let ago = t.updated > 0 ? IdeStore.ago(now, t.updated) : ""
        return [proj, ago].filter { !$0.isEmpty }.joined(separator: ", ")
    }
    static func projectDraftKey(for slug: String) -> String {
        let clean = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        return clean.isEmpty ? "chat:new" : "project:\(clean)"
    }
    static func emptyProjectComposerTarget(route: CalmRailRoute, overlayTaskId: Int?, allTasks: [TaskItem], projects: [ProjectItem]) -> (slug: String, label: String, folder: String, draftKey: String)? {
        guard overlayTaskId == nil, case .project(let rawSlug) = route else { return nil }
        let canon = canonicalProjectSlug(rawSlug, projects: projects)
        guard isNamedProject(canon) else { return nil }
        let lead = buildProjectLead(slug: canon, allTasks: allTasks, projects: projects)
        guard lead.leadAgent?.representative == nil else { return nil }
        let folder = projects.first(where: { $0.slug.caseInsensitiveCompare(canon) == .orderedSame })?.path.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return (canon, lead.label, folder, projectDraftKey(for: canon))
    }

}

extension IdeStore {
    @discardableResult func transferSession(_ task: TaskItem, onStage: ((String) -> Void)? = nil) async -> Bool {
        guard task.id > 0, task.isExternalSession, let dir = CalmRailModel.transferDirection(for: task) else { return false }
        onStage?("Syncing workspace & moving to Cloud…")
        guard let res = await api("POST", "/api/sessions/\(task.id)/transfer", body: ["direction": dir, "target": "hive", "session_id": task.id], timeout: 90) as? [String: Any] else {
            flash("Transfer to Cloud failed — check connection and try again")
            return false
        }
        if res["ok"] as? Bool == false || ((res["error"] as? String).map { !$0.isEmpty } ?? false) {
            let err = (res["error"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Couldn’t transfer session to Cloud"
            flash(err)
            return false
        }
        onStage?("Syncing session…")
        let targetAid = (res["agent_id"] as? NSNumber)?.intValue ?? task.agentId
        for i in tasks.indices where tasks[i].id == task.id || (targetAid > 0 && tasks[i].agentId == targetAid) || tasks[i].groupKey == task.groupKey {
            tasks[i].agentRole = "worker"
            tasks[i].sessionIsExternal = false
            tasks[i].executionTarget = "vm"
            if tasks[i].mode == "external" { tasks[i].mode = tasks[i].id == task.id ? "direct" : "checklist" }
        }
        if loadedTask?.id == task.id {
            loadedTask?.agentRole = "worker"
            loadedTask?.sessionIsExternal = false
            loadedTask?.executionTarget = "vm"
            if loadedTask?.mode == "external" { loadedTask?.mode = "direct" }
        }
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
    @State var agentTaskFilter = "done"
    @State var taskVisibleLimit = 60
    @State var sidebarSection = 0
    @State var activeViewId = "goals"
    @State var projFilter = "done"
    @State var expandedThreads: Set<Int> = []
    @State var collapsedThreads: Set<Int> = []
    @State var projQuery = ""
    @State var viewQuery = ""
    @State var showFullKB = false
    @State var addonsTab = 0
    @State var showQuietProj = false
    @State var showAllReview = false
    @State var expandedKey: String? = nil
    @State var showSettingsModal = false
    @State var overlayTaskId: Int? = nil
    @State var unreadNav = UnreadReviewSession()
    @State var transferringId: Int? = nil
    @State var transferStageText = ""
    @State var keepUnreadIds: Set<Int> = []
    @State var markedReadVisitTaskId: Int? = nil
    @State var pendingQuote: (id: Int, text: String)?
    @State var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State var pendingAttachments: [PendingAttachmentItem] = []
    @State var overlayPendingQuote: (id: Int, text: String)?
    @State var overlayPendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State var overlayPendingAttachments: [PendingAttachmentItem] = []
    @State var focusToken = 0

    var folderProjectsList: [CalmRailProjectSummary] { CalmRailModel.buildFolderProjects(tasks: s.allTasks, projects: s.projects, vmConnected: s.vmConnected) }
    var standaloneSessionsList: [CalmRailAgentSession] { CalmRailModel.buildStandaloneSessions(tasks: s.allTasks, projects: s.projects) }
    var projectsList: [CalmRailProjectSummary] { CalmRailModel.buildProjects(tasks: s.allTasks, projects: s.projects, vmConnected: s.vmConnected) }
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

    var emptyProjectComposerTarget: (slug: String, label: String, folder: String, draftKey: String)? {
        CalmRailModel.emptyProjectComposerTarget(route: route, overlayTaskId: overlayTaskId, allTasks: s.allTasks, projects: s.projects)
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
            agentTaskFilter = CalmRailModel.savedTaskFilter(for: "proj:\(canon.lowercased())")
            if let rep = CalmRailModel.buildProjectLead(slug: canon, allTasks: s.allTasks, projects: s.projects).leadAgent?.representative {
                s.open(task: rep.id)
                s.activeOutcomeTaskId = nil
                s.sessionTab = .tasks
                s.refreshChat()
            }
        } else {
            projFilter = CalmRailModel.savedTaskFilter(for: "proj:\(canon.lowercased())")
            route = .project(canon)
        }
    }

    var activeSessionContext: (slug: String, baseDir: String?, item: TaskItem?, tasks: [TaskItem], subs: [SubagentItem]) {
        switch route {
        case .project(let sl):
            let canon = CalmRailModel.canonicalProjectSlug(sl, projects: s.projects)
            let lead = CalmRailModel.buildProjectLead(slug: canon, allTasks: s.allTasks, projects: s.projects, liveSubagents: s.subagents)
            return (canon, s.resolvedProjectBaseDir(slug: canon), lead.leadAgent?.representative, lead.leadAgent?.tasks ?? [], lead.secondarySubagents)
        case .agent(let key, let fid):
            let raw = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == key }
            let list = IdeStore.sortPanelTasks(raw)
            let fb = s.allTasks.first(where: { $0.id == fid && !$0.isOwnerTask }) ?? s.task
            let item = list.first(where: { $0.id == fid }) ?? list.first ?? fb
            let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
            return (slug, s.resolvedProjectBaseDir(slug: slug), item, list, SubagentItem.sorted(s.subagents))
        case .task(let tid):
            let item = s.allTasks.first(where: { $0.id == tid }) ?? s.loadedTask ?? s.task
            let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
            let list = item.map { t in IdeStore.sortPanelTasks(s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey }) } ?? []
            return (slug, s.resolvedProjectBaseDir(slug: slug), item, list, SubagentItem.sorted(s.subagents))
        default:
            let slug = activeProjectSlug ?? ""
            return (slug, s.resolvedProjectBaseDir(slug: slug), s.task, s.task.map { [$0] } ?? [], SubagentItem.sorted(s.subagents))
        }
    }

    func navigateToAgent(taskId tid: Int) {
        guard tid > 0 else { return }
        closeTaskOverlay(restoreSession: false)
        let t = s.allTasks.first(where: { $0.id == tid }) ?? (s.loadedTask?.id == tid ? s.loadedTask : nil)
        let matchedSub = s.subagents.first(where: { $0.taskId == tid })
        if let t {
            let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
            if t.isSubagentTask || t.parentTaskId > 0 || matchedSub != nil || CalmRailModel.isSecondaryProjectSubagent(t, projects: s.projects) {
                let subId = matchedSub?.id ?? "\(tid)"
                let parent = t.parentTaskId > 0 ? s.allTasks.first(where: { $0.id == t.parentTaskId }) : nil
                let pSlug = CalmRailModel.canonicalProjectSlug((parent ?? t).project, projects: s.projects)
                if CalmRailModel.isNamedProject(pSlug) {
                    let lead = CalmRailModel.buildProjectLead(slug: pSlug, allTasks: s.allTasks, projects: s.projects, liveSubagents: s.subagents)
                    let pTid = parent?.id ?? lead.leadAgent?.representative.id ?? tid
                    s.pendingInspectSubagentId = subId; route = .project(pSlug); agentTab = .tasks
                    s.open(task: pTid); s.activeOutcomeTaskId = nil; s.sessionTab = .tasks
                    s.rightPanelOpen = true; s.rightPanelTab = .subagents
                    let hit = matchedSub ?? (lead.secondarySubagents + s.subagents).first(where: { $0.taskId == tid || $0.id == subId || $0.id == "task:\(tid)" || $0.id == "task-\(tid)" })
                    if let hit { s.pendingInspectSubagentId = nil; s.openSubagentHistory(hit, parentTaskId: pTid) } else { s.refreshChat() }
                } else if let parent {
                    s.pendingInspectSubagentId = subId
                    openAgent(sessionKey: parent.groupKey, focusTaskId: parent.id, tab: .tasks, inspectSub: matchedSub)
                    s.rightPanelOpen = true; s.rightPanelTab = .subagents
                    if matchedSub == nil, let hit = s.subagents.first(where: { $0.taskId == tid || $0.id == subId || $0.id == "task:\(tid)" || $0.id == "task-\(tid)" }) { s.pendingInspectSubagentId = nil; s.openSubagentHistory(hit, parentTaskId: parent.id) }
                } else { openAgent(sessionKey: t.groupKey, focusTaskId: t.id, tab: .tasks) }
                return
            }
            if CalmRailModel.isNamedProject(sl) { openProject(sl); return }
            openAgent(sessionKey: t.groupKey, focusTaskId: t.id, tab: .tasks); return
        }
        if let matchedSub { s.rightPanelOpen = true; s.rightPanelTab = .subagents; s.openSubagentHistory(matchedSub, parentTaskId: s.selectedChat ?? tid); return }
        openAgent(sessionKey: "t:\(tid)", focusTaskId: tid, tab: .tasks)
    }

    func openAgent(sessionKey: String, focusTaskId: Int, tab: CalmRailAgentTab = .tasks, inspectSub: SubagentItem? = nil) {
        closeTaskOverlay(restoreSession: false)
        route = .agent(sessionKey, focusTaskId)
        agentTab = tab
        agentTaskFilter = CalmRailModel.savedTaskFilter(for: "sess:\(sessionKey)")
        if inspectSub == nil { s.inspectedSubagent = nil }
        s.open(task: focusTaskId)
        s.activeOutcomeTaskId = nil
        s.sessionTab = (tab == .logs ? .activity : .tasks)
        s.refreshChat()
        if let inspectSub {
            s.rightPanelOpen = true
            s.rightPanelTab = .subagents
            s.openSubagentHistory(inspectSub, parentTaskId: focusTaskId)
        }
    }

    func openTask(_ id: Int, keepUnreadSnapshot: Bool = false) {
        if !keepUnreadSnapshot || !unreadNav.active {
            let prefA: String = { if case .agent(let k, _) = route { return k }; return "" }()
            unreadNav.open(id, tasks: s.allTasks, projects: s.projects, project: route == .home ? "" : (activeProjectSlug ?? ""), agentKey: prefA)
        } else { unreadNav.sync(s.allTasks, s.projects) }
        if let prevId = overlayTaskId, prevId != id {
            overlayPendingQuote = nil; overlayPendingElement = nil; overlayPendingAttachments.removeAll()
            if markedReadVisitTaskId == prevId { markedReadVisitTaskId = nil }
            if let prev = s.allTasks.first(where: { $0.id == prevId }), IdeStore.shouldAutoMarkReadOnLeave(prev, keptUnread: keepUnreadIds) { s.markPanelTaskReadImmediately(prevId) }
        }
        keepUnreadIds.remove(id); if markedReadVisitTaskId == id { markedReadVisitTaskId = nil }
        overlayTaskId = id; s.setActiveTaskDraft(id); s.inspectedSubagent = nil
        s.open(task: id); s.activeOutcomeTaskId = id; s.sessionTab = .tasks; s.fetchTaskOutcome(id); markOpenedTaskReadIfNeeded(id)
    }

    func stepUnread(_ delta: Int) {
        guard let cur = overlayTaskId, let tid = unreadNav.step(delta, from: cur, tasks: s.allTasks, projects: s.projects) else { return }
        if route != .home, let t = s.allTasks.first(where: { $0.id == tid }) {
            let tSlug = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects), curSlug = activeProjectSlug ?? ""
            let curA: String = { if case .agent(let k, _) = route { return k }; return "" }()
            if CalmRailModel.isNamedProject(tSlug), tSlug != curSlug { route = .project(tSlug); agentTab = .tasks; agentTaskFilter = CalmRailModel.savedTaskFilter(for: "proj:\(tSlug.lowercased())") }
            else if !CalmRailModel.isNamedProject(tSlug), !t.isOwnerTask, (tSlug != curSlug || curA != t.groupKey) { route = .agent(t.groupKey, tid); agentTab = .tasks; agentTaskFilter = CalmRailModel.savedTaskFilter(for: "sess:\(t.groupKey)") }
        }
        openTask(tid, keepUnreadSnapshot: true)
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
                s.sessionTab = (agentTab == .logs ? .activity : .tasks)
            }
        case .agent(let key, let fid):
            let cur = s.task
            if cur == nil || cur!.isOwnerTask || cur!.groupKey != key {
                s.open(task: fid)
                s.activeOutcomeTaskId = nil
                s.sessionTab = (agentTab == .logs ? .activity : .tasks)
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
        unreadNav.reset()
        overlayPendingQuote = nil; overlayPendingElement = nil; overlayPendingAttachments.removeAll()
        s.activeOutcomeTaskId = nil
        if case .task(let tid) = route { s.setActiveTaskDraft(tid) } else { s.setActiveTaskDraft(nil) }
        if restoreSession && s.inspectedSubagent == nil {
            restoreUnderlyingSessionIfNeeded()
        }
    }

    func openTaskOrWaitingSubagent(_ t: TaskItem) {
        if t.subagentOwnerWaitingCount > 0, let firstSubId = t.waitingSubagentIds.first, !firstSubId.isEmpty {
            let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
            let isNonOwnerParent = !(t.status == "needs" && !t.isPausedNonOwner)
            if isNonOwnerParent {
                s.pendingInspectSubagentId = firstSubId
                if CalmRailModel.isNamedProject(sl) {
                    closeTaskOverlay(restoreSession: false)
                    route = .project(sl); agentTab = .tasks
                    s.open(task: t.id)
                    s.activeOutcomeTaskId = nil
                    s.sessionTab = .tasks
                } else {
                    openAgent(sessionKey: t.groupKey, focusTaskId: t.id, tab: .tasks)
                }
                s.rightPanelOpen = true
                s.rightPanelTab = .subagents
                if let hit = SubagentItem.resolveWaiting(id: firstSubId, in: s.subagents) {
                    s.pendingInspectSubagentId = nil
                    s.openSubagentHistory(hit, parentTaskId: t.id)
                } else {
                    s.refreshChat()
                }
                return
            }
        }
        openTask(t.id)
    }

    func reviewFirstUnread() {
        let prefA: String = { if case .agent(let k, _) = route { return k }; return "" }()
        if let tid = UnreadReviewSession.firstUnreadId(tasks: s.allTasks, projects: s.projects, project: route == .home ? "" : (activeProjectSlug ?? ""), agentKey: prefA) { openTask(tid) }
    }
    func focusActiveComposer() {
        if overlayTaskId != nil || sessionComposerTask != nil || emptyProjectComposerTarget != nil { focusToken += 1 }
        else if route == .home { NotificationCenter.default.post(name: .init("hive.focusComposer"), object: nil) }
    }
    func switchFilterTab(index: Int) {
        let ids = ["not_started", "in_progress", "done"]
        guard overlayTaskId == nil, !showSettingsModal, ids.indices.contains(index) else { return }
        let target = ids[index]
        switch route {
        case .project(let sl):
            let canon = CalmRailModel.canonicalProjectSlug(sl, projects: s.projects)
            if CalmRailModel.isNamedProject(canon) { agentTaskFilter = target } else { projFilter = target }
            CalmRailModel.saveTaskFilter(target, for: "proj:\(canon.lowercased())")
        case .agent(let key, let fid):
            let item = s.allTasks.first(where: { $0.id == fid && !$0.isOwnerTask }) ?? s.task
            let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
            let named = CalmRailModel.isNamedProject(slug) && (CalmRailModel.projectHasFolder(slug, projects: s.projects) || !s.projects.contains { $0.slug.caseInsensitiveCompare(slug) == .orderedSame })
            agentTaskFilter = target; CalmRailModel.saveTaskFilter(target, for: named ? "proj:\(slug.lowercased())" : "sess:\(item?.groupKey ?? key)")
        default: break
        }
    }

    func openHome() { closeTaskOverlay(restoreSession: false); route = .home; s.inspectedSubagent = nil; s.openHive() }
    func closeSettings() { showSettingsModal = false; if [.devices, .accounts, .rules].contains(s.page) { s.page = .agents } }
    func addQuote(_ q: String) { let t = q.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; focusToken += 1; if overlayTaskId != nil { overlayPendingQuote = (focusToken, t) } else { pendingQuote = (focusToken, t) } }
    func addElement(_ r: WorkspaceElementRef) { focusToken += 1; if overlayTaskId != nil { overlayPendingElement = (focusToken, r) } else { pendingElement = (focusToken, r) } }
    func addAttach(_ u: URL) { focusToken += 1; if overlayTaskId != nil { overlayPendingAttachments.append(.init(id: focusToken, url: u)) } else { pendingAttachments.append(.init(id: focusToken, url: u)) } }
    func runTransfer(_ t: TaskItem) {
        guard transferringId == nil else { return }
        transferringId = t.id
        transferStageText = "Transferring to Cloud…"
        Task {
            _ = await s.transferSession(t) { stage in transferStageText = stage }
            transferringId = nil
            transferStageText = ""
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            leftRail.frame(width: 232).background(Ink.side)
            Rectangle().fill(Ink.line).frame(width: 1)
            if !(s.rightPanelOpen && s.rightPanelFullscreen) {
                VStack(spacing: 0) {
                    if !s.serverOnline || s.tccNotice || s.savedVmBackup != nil { ConnectionBanner(s: s).padding(.top, 10) }
                    mainCanvas.frame(maxWidth: .infinity, maxHeight: .infinity)
                    if let composerTask = sessionComposerTask {
                        let assoc: TaskItem? = { if case .task = route { return composerTask }; return nil }()
                        let composerFilesKey = assoc.map { IdeStore.taskDetailDraftKey(for: $0.id) } ?? s.sessionDraftKey
                        Composer(s: s, files: s.filesBinding(for: composerFilesKey), pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, fullWidth: false, sessionLevel: true, associatedTask: assoc)
                            .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity)
                    } else if let target = emptyProjectComposerTarget {
                        EmptyProjectComposer(s: s, slug: target.slug, label: target.label, folder: target.folder, draftKey: target.draftKey, pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken)
                            .id(target.draftKey)
                            .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Ink.bg)
                .overlay(alignment: .bottomTrailing) {
                    if !s.statusNote.isEmpty {
                        Text(s.statusNote)
                            .font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(2)
                            .padding(.horizontal, 12).padding(.vertical, 8)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.strong)).padding(16)
                    }
                }
            }
            if s.rightPanelOpen {
                let ctx = activeSessionContext
                if !s.rightPanelFullscreen { RightPanelResizeHandle(s: s) }
                CalmRailRightPanel(
                    s: s, projectSlug: ctx.slug, localBaseDir: ctx.baseDir,
                    sessionItem: ctx.item, sessionTasks: ctx.tasks, sortedSubs: ctx.subs,
                    onPickElement: addElement, onQuote: addQuote,
                    onClose: { s.rightPanelFullscreen = false; s.rightPanelOpen = false }
                )
                .frame(maxWidth: s.rightPanelFullscreen ? .infinity : min(max(s.rightPanelWidth, 320), 860), maxHeight: .infinity)
                .frame(width: s.rightPanelFullscreen ? nil : min(max(s.rightPanelWidth, 320), 860))
            }
        }
        .rightPanelEscapeHandler(s: s, blocked: showSettingsModal || overlayTaskId != nil)
        .modifier(CalmRailShortcutsModifier(
            canSwitchFilter: overlayTaskId == nil && !showSettingsModal && { switch route { case .project, .agent: return true; default: return false } }(),
            canReviewUnread: overlayTaskId == nil && !showSettingsModal,
            onSwitchFilter: { switchFilterTab(index: $0) },
            onReviewUnread: { reviewFirstUnread() },
            onFocusComposer: { focusActiveComposer() },
            onToggleRightPanel: { s.rightPanelOpen.toggle() }
        ))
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
            }
        }
        .onAppear {
            let savedW = UserDefaults.standard.double(forKey: "hive.rightPanelWidth")
            if savedW >= 320 && savedW <= 860 { s.rightPanelWidth = CGFloat(savedW) }
            FileViewerPanel.shared.openInRightPanelHandler = { target, slug, dir in
                if overlayTaskId != nil { closeTaskOverlay(restoreSession: false) }
                return s.openFileInRightPanel(target: target, projectSlug: slug, baseDir: dir)
            }
            syncFromStore()
        }
        .onChange(of: s.page) { _, _ in syncFromStore() }
        .onChange(of: route) { oldRoute, newRoute in
            taskVisibleLimit = 60
            if case .view(let vid) = newRoute { activeViewId = vid }
            if case .project(let sl) = newRoute {
                let f = CalmRailModel.savedTaskFilter(for: "proj:\(sl.lowercased())")
                if CalmRailModel.isNamedProject(sl) { agentTaskFilter = f } else { projFilter = f }
            } else if case .agent(let key, _) = newRoute {
                agentTaskFilter = CalmRailModel.savedTaskFilter(for: "sess:\(key)")
            }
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
                    s.setActiveTaskDraft(newId)
                    keepUnreadIds.remove(newId)
                    s.fetchTaskOutcome(newId)
                    markOpenedTaskReadIfNeeded(newId)
                }
            } else if overlayTaskId == nil {
                s.setActiveTaskDraft(nil)
            }
        }
        .onChange(of: s.tasks.count) { _, _ in
            if case .agent(let k, let fid) = route, k.hasPrefix("t:"),
               let live = s.allTasks.first(where: { $0.id == fid && !$0.isOwnerTask }),
               live.groupKey != k {
                route = .agent(live.groupKey, fid)
            }
            if let tid = overlayTaskId { unreadNav.sync(s.allTasks, s.projects); markOpenedTaskReadIfNeeded(tid) }
            else if case .task(let tid) = route { markOpenedTaskReadIfNeeded(tid) }
        }
        .onChange(of: agentTaskFilter) { _, _ in
            taskVisibleLimit = 60
        }
        .onChange(of: s.inspectedSubagent?.id) { _, nextId in
            if nextId != nil {
                if overlayTaskId != nil { closeTaskOverlay(restoreSession: false) }
                s.rightPanelOpen = true
                s.rightPanelTab = .subagents
            }
        }
        .onChange(of: s.notificationNavSeq) { _, _ in
            let tid = s.notificationNavTaskId
            guard tid > 0 else { return }
            let subId = s.notificationNavSubagentId
            if let t = s.allTasks.first(where: { $0.id == tid }) ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) {
                let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
                if !subId.isEmpty {
                    s.pendingInspectSubagentId = subId
                    closeTaskOverlay(restoreSession: false)
                    if CalmRailModel.isNamedProject(sl) { route = .project(sl); agentTab = .tasks }
                    else { route = .agent(t.groupKey, tid); agentTab = .tasks }
                    s.rightPanelOpen = true
                    s.rightPanelTab = .subagents
                    if let hit = SubagentItem.resolveWaiting(id: subId, in: s.subagents) {
                        s.pendingInspectSubagentId = nil
                        s.openSubagentHistory(hit, parentTaskId: tid)
                    } else {
                        s.refreshChat()
                    }
                    return
                }
            }
            openTask(tid)
        }
        .onChange(of: s.agentNavSeq) { _, _ in navigateToAgent(taskId: s.agentNavTaskId) }
        .onChange(of: s.archivedProjectSeq) { _, _ in
            let archived = s.lastArchivedProjectSlug
            if !archived.isEmpty, activeProjectSlug?.caseInsensitiveCompare(archived) == .orderedSame {
                openHome()
            }
        }
        .onChange(of: s.selectedChat) { _, next in
            guard s.page == .chat, let tid = next else { return }
            if overlayTaskId == tid { return }
            let target = s.allTasks.first(where: { $0.id == tid }) ?? (s.loadedTask?.id == tid ? s.loadedTask : nil)
            if let t = target {
                let sl = CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
                if case .project(let cur) = route, CalmRailModel.isNamedProject(cur), cur == sl { return }
                if case .agent(let k, _) = route, (t.groupKey == k || k == "t:\(tid)") { route = .agent(t.groupKey, tid); return }
                if route == .home, !t.isOwnerTask {
                    closeTaskOverlay(restoreSession: false)
                    if CalmRailModel.isNamedProject(sl) { route = .project(sl); agentTab = .tasks; agentTaskFilter = "in_progress"; return }
                    route = .agent(t.groupKey, tid); agentTab = .tasks; agentTaskFilter = "in_progress"; return
                }
            }
            if route == .home {
                closeTaskOverlay(restoreSession: false)
                let fallbackSlug = CalmRailModel.canonicalProjectSlug(s.selectedProject, projects: s.projects)
                if CalmRailModel.isNamedProject(fallbackSlug) { route = .project(fallbackSlug); agentTab = .tasks; agentTaskFilter = "in_progress"; return }
                route = .agent("t:\(tid)", tid); agentTab = .tasks; agentTaskFilter = "in_progress"; return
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
            else if route == .orchestrator { route = .home }
            else if case .alwaysOnAgent = route { route = .home }
        }
    }

    var leftRail: some View {
        let allTasks = s.allTasks
        let projs = CalmRailModel.buildFolderProjects(tasks: allTasks, projects: s.projects, vmConnected: s.vmConnected)
        let sessions = CalmRailModel.buildStandaloneSessions(tasks: allTasks, projects: s.projects)
        let waitN = allTasks.filter { $0.countsAsWaiting && !$0.isSubagentTask && !CalmRailModel.isSecondaryProjectSubagent($0, projects: s.projects) && !$0.isOwnerTask }.count
        let curProjectSlug = activeProjectSlug
        let isViewRoute: Bool = { if case .view = route { return true }; return false }()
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

            HStack(spacing: 2) {
                sidebarSegment("Projects (\(projs.count))", active: sidebarSection == 0) { sidebarSection = 0 }
                sidebarSegment("Sessions (\(sessions.count))", active: sidebarSection == 1) { sidebarSection = 1 }
            }
            .padding(2)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    if sidebarSection == 0 {
                        if projs.isEmpty {
                            Text("No folder-backed projects yet.").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.horizontal, 8).padding(.vertical, 6)
                        }
                        ForEach(showQuietProj ? projs : Array(projs.prefix(10))) { p in
                            let on = curProjectSlug == p.slug && {
                                switch route {
                                case .project(let sl): return sl == p.slug
                                case .agent, .task: return true
                                default: return false
                                }
                            }()
                            let sm = CalmRailModel.sidebarCountMeta(waiting: p.waitingCount, unreadDone: p.unreadDoneCount, done: p.doneCount, active: p.activeCount)
                            let tipParts = [p.waitingCount > 0 ? "\(p.waitingCount) waiting" : nil, p.unreadDoneCount > 0 ? "\(p.unreadDoneCount) unread" : nil, p.activeCount > 0 ? "\(p.activeCount) running" : nil].compactMap { $0 }
                            railItem(
                                p.label,
                                dot: sm.dot,
                                active: on,
                                meta: sm.text,
                                accent: sm.isAccent,
                                good: sm.isGood,
                                isCloud: p.isCloud,
                                helpText: tipParts.isEmpty ? p.label : "\(p.label) (\(tipParts.joined(separator: ", ")))"
                            ) { openProject(p.slug) }
                            .contextMenu {
                                sessionContextMenu(
                                    item: p.focusTask,
                                    title: p.label,
                                    isStandaloneSession: false,
                                    projectSlug: p.slug,
                                    projectPath: p.path,
                                    hasTasks: p.focusTask != nil || p.totalCount > 0 || p.doneCount > 0,
                                    unreadDoneCount: p.unreadDoneCount
                                )
                            }
                        }
                        if projs.count > 10 {
                            Button(showQuietProj ? "Hide quieter projects" : "Show \(projs.count - 10) more") { showQuietProj.toggle() }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                                .padding(.horizontal, 8).padding(.top, 2)
                        }
                    } else {
                        if sessions.isEmpty {
                            Text("No standalone sessions yet.").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.horizontal, 8).padding(.vertical, 6)
                        }
                        ForEach(sessions) { ag in
                            let on: Bool = {
                                if case .agent(let k, _) = route { return k == ag.id }
                                return false
                            }()
                            let sm = CalmRailModel.sidebarCountMeta(waiting: ag.waitingCount, unreadDone: ag.unreadDoneCount, done: ag.doneCount, active: ag.activeCount, hasError: ag.hasError)
                            let isCloud = CalmRailModel.rowIsCloud(project: nil, focusTask: ag.representative, tasks: ag.tasks, vmConnected: s.vmConnected)
                            let tipParts = [ag.waitingCount > 0 ? "\(ag.waitingCount) waiting" : nil, ag.unreadDoneCount > 0 ? "\(ag.unreadDoneCount) unread" : nil, ag.workingCount > 0 ? "\(ag.workingCount) running" : nil].compactMap { $0 }
                            railItem(
                                ag.title,
                                dot: sm.dot,
                                active: on,
                                meta: sm.text,
                                accent: sm.isAccent,
                                good: sm.isGood,
                                isCloud: isCloud,
                                helpText: tipParts.isEmpty ? ag.title : "\(ag.title) (\(tipParts.joined(separator: ", ")))"
                            ) { openAgent(sessionKey: ag.id, focusTaskId: ag.representative.id) }
                            .contextMenu {
                                sessionContextMenu(item: ag.representative, title: ag.title, isStandaloneSession: true)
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
                if s.macUpdateAvailable || s.macUpdateNeedsRestart {
                    let installFirst = s.macUpdateAvailable || s.macUpdateInstalling
                    let installFailed = installFirst && !s.macUpdateInstalling && IdeStore.isUpdateFailureDetail(s.macUpdateDetail)
                    let fg = installFailed ? Ink.alert : Ink.honey
                    Button { installFirst ? s.installMacApp() : s.restartToApplyMacUpdate() } label: {
                        HStack(spacing: 8) {
                            if s.macUpdateInstalling { Spinner() } else { Image(systemName: installFailed ? "exclamationmark.triangle" : (installFirst ? "arrow.down.circle" : "arrow.clockwise.circle")).font(.system(size: 13)).foregroundStyle(fg) }
                            Text(s.macUpdateInstalling ? "Installing…" : (installFirst ? "Install to Update" : "Restart to Update")).font(Ink.bodyFont(.medium)).foregroundStyle(fg).lineLimit(1)
                            Spacer(minLength: 4)
                            if installFailed { Text("Failed").font(Ink.metaFont(.medium)).foregroundStyle(Ink.alert.opacity(0.85)) }
                        }.padding(.horizontal, 9).frame(height: 31)
                            .background(installFailed ? Ink.alertBg : Ink.honeyBg, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(installFailed ? Ink.alertLine : Color.clear))
                            .contentShape(RoundedRectangle(cornerRadius: 8))
                    }.buttonStyle(HandPlain()).handCursor().disabled(s.macUpdateInstalling)
                        .help(s.macUpdateDetail.isEmpty ? (installFirst ? "Install Hive update" : "Restart Hive to apply update") : s.macUpdateDetail)
                }
                railNav("Knowledge", icon: "books.vertical", active: isViewRoute, meta: "") {
                    viewQuery = ""; expandedKey = nil; showFullKB = false; route = .view(activeViewId)
                    if s.facts.isEmpty { s.show(.knowledge) }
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

    func sidebarSegment(_ title: String, active: Bool, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            Text(title)
                .font(Ink.metaFont(.medium).monospacedDigit())
                .foregroundStyle(active ? Ink.text : Ink.muted)
                .lineLimit(1)
                .frame(maxWidth: .infinity)
                .frame(height: 24)
                .background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                .contentShape(RoundedRectangle(cornerRadius: 6))
        }.buttonStyle(HandPlain()).handCursor()
    }

    @ViewBuilder func sessionContextMenu(item: TaskItem?, title: String, isStandaloneSession: Bool, projectSlug: String = "", projectPath: String = "", hasTasks: Bool = false, unreadDoneCount: Int = 0) -> some View {
        if unreadDoneCount > 0 && !projectSlug.isEmpty {
            Button { s.markAllDoneTasksRead(projectSlug: projectSlug) } label: { Label("Mark all read (\(unreadDoneCount))", systemImage: "checkmark.circle") }
            Divider()
        }
        if let item {
            if item.status == "working" || item.status == "open" {
                Button { s.pauseTask(item.id) } label: { Label("Pause", systemImage: "pause") }
            } else if item.status == "idle" {
                Button { s.resumeTask(item.id) } label: { Label("Resume", systemImage: "play") }
            }
            Button { s.setPinned(item, pinned: !item.pinned) } label: {
                Label(item.pinned ? "Unpin from Home" : "Pin to Home", systemImage: item.pinned ? "pin.slash" : "pin")
            }
            Button { s.promptRenameTask(item, currentTitle: title) } label: { Label("Rename session…", systemImage: "pencil") }
            if isStandaloneSession {
                Button { s.assignFolderToSession(item) } label: { Label("Assign folder → Project…", systemImage: "folder.badge.plus") }
            }
            if s.vmConnected {
                Divider()
                Button { s.handoffSession(taskId: item.id, target: "mac") } label: { Label("Run Local on Mac", systemImage: "laptopcomputer") }
                Button {
                    if item.isExternalSession {
                        runTransfer(item)
                    } else {
                        s.handoffSession(taskId: item.id, target: "vm")
                    }
                } label: { Label("Hand off to Cloud VM", systemImage: "cloud") }
            }
            if item.status != "dropped" {
                Divider()
                Button(role: .destructive) { s.retireTask(item.id, title: title) } label: { Label("Retire session…", systemImage: "archivebox") }
            }
        }
        if !isStandaloneSession && !projectSlug.isEmpty {
            if item != nil && !projectPath.isEmpty { Divider() }
            if item == nil {
                Button { openProject(projectSlug) } label: { Label("Open project", systemImage: "folder") }
            }
            if !projectPath.isEmpty {
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(projectPath, forType: .string)
                    s.flash("Copied folder path.")
                } label: { Label("Copy folder path", systemImage: "doc.on.doc") }
            }
            Divider()
            Button(role: .destructive) { s.archiveProject(slug: projectSlug, title: title, hasTasks: hasTasks || item != nil) } label: { Label("Archive project…", systemImage: "archivebox") }
        }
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

    func railItem(_ title: String, dot: Color, active: Bool, meta: String, accent: Bool = false, good: Bool = false, isCloud: Bool? = nil, helpText: String? = nil, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 7) {
                Circle().fill(dot).frame(width: 6, height: 6)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(active ? Ink.text : Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                if let isCloud {
                    Image(systemName: isCloud ? "cloud" : "laptopcomputer")
                        .font(.system(size: 10))
                        .foregroundStyle(Ink.faint)
                        .help(isCloud ? "Cloud VM" : "Local on Mac")
                }
                if !meta.isEmpty { Text(meta).font(Ink.metaFont.monospacedDigit()).foregroundStyle(accent ? Ink.honey : (good ? Ink.good : Ink.faint)) }
            }.padding(.horizontal, 9).frame(height: 29).background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 7)).contentShape(RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(HandPlain()).handCursor().help(helpText ?? title)
    }

    func zeroSubtitleRow(dot: Color? = nil, statusIcon: TaskStatusGlyph? = nil, title: String, right: String, exception: Bool = false, alert: Bool = false, selected: Bool = false, dimmed: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 10) {
                if let statusIcon { TaskStatusIcon(statusIcon) }
                else if let dot { Circle().fill(dot).frame(width: 6, height: 6) }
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
        let busy = transferringId == t.id
        if let label = CalmRailModel.transferButtonLabel(for: t) ?? (busy ? "Transferring to Cloud…" : nil) {
            let shown = busy ? (transferStageText.isEmpty ? "Transferring to Cloud…" : transferStageText) : label
            Button { runTransfer(t) } label: {
                HStack(spacing: 5) {
                    if busy { Spinner() } else { Image(systemName: "arrow.down.left.circle").font(.system(size: 11.5, weight: .medium)) }
                    Text(shown).font(Ink.metaFont(.medium)).lineLimit(1)
                }
                .foregroundStyle(busy ? Ink.honey : Ink.text)
                .padding(.horizontal, 10).frame(height: 28)
                .background(busy ? Ink.honeyBg : Ink.card, in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(busy ? Ink.honey.opacity(0.45) : Ink.strong))
                .contentShape(RoundedRectangle(cornerRadius: 7))
            }.buttonStyle(HandPlain()).handCursor().disabled(transferringId != nil).fixedSize()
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
        if let tid = overlayTaskId {
            let backLbl: String = {
                if route == .home { return "Home" }
                if let sl = activeProjectSlug, CalmRailModel.isNamedProject(sl) { return CalmRailModel.projectLabel(for: sl, projects: s.projects) }
                return activeSessionContext.item.map { CalmRailModel.cleanTitle($0.sessionTitle.isEmpty ? $0.displayTitle : $0.sessionTitle) } ?? "Back"
            }()
            TaskDetailOverlayCard(
                tid: tid,
                backLabel: backLbl,
                s: s,
                pendingQuote: $overlayPendingQuote,
                pendingElement: $overlayPendingElement,
                pendingAttachments: $overlayPendingAttachments,
                focusToken: focusToken,
                keptUnread: keepUnreadIds.contains(tid),
                unreadNav: unreadNav.snapshot(tid: tid, tasks: s.allTasks, projects: s.projects),
                onStepUnread: { stepUnread($0) },
                onClose: { closeTaskOverlay() },
                onQuote: addQuote,
                onSelectTask: { openTask($0) },
                onToggleKeepUnread: { item in
                    if keepUnreadIds.contains(item.id) { keepUnreadIds.remove(item.id) }
                    else { keepUnreadIds.insert(item.id); s.setTaskReviewed(item, reviewed: false) }
                }
            )
        } else {
            switch route {
            case .home: homeCanvas
            case .project(let sl): projectCanvas(slug: sl)
            case .agent(let key, let fid): agentCanvas(sessionKey: key, focusTaskId: fid)
            case .task(let tid): taskCanvas(tid: tid)
            case .view(let vid): viewCanvas(vid: vid)
            case .addons: addonsCanvas
            case .alwaysOn: alwaysOnCanvas
            case .alwaysOnAgent(let aid): alwaysOnAgentCanvas(id: aid)
            case .orchestrator:
                alwaysOnAgentCanvas(id: "orchestrator")
            }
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
            agentTitle: lead.label,
            projSlug: lead.slug,
            projLabel: lead.label,
            isNamedProjectLead: true,
            item: rep,
            sessTasks: lead.leadAgent?.tasks ?? [],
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
        let scopeKey = "proj:\(canon.lowercased())"
        let notStartedAgents = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks).contains(where: { CalmRailModel.isTaskNotStarted($0, allTasks: s.allTasks, projects: s.projects) }) }
        let inProgressAgents = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks).contains(where: { CalmRailModel.isTaskInProgress($0, allTasks: s.allTasks, projects: s.projects) }) }
        let unreadAgents = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks).contains(where: CalmRailModel.isTaskUnreadDone) }
        let doneAgents = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks).contains(where: CalmRailModel.isTaskDone) }
        let projTabs = CalmRailModel.taskFilterTabs(notStarted: notStartedAgents.count, inProgress: inProgressAgents.count, unread: unreadAgents.count, done: doneAgents.count)
        let effProjFilter = CalmRailModel.effectiveTaskFilter(current: projFilter, tabs: projTabs)
        let baseAgents = effProjFilter == "not_started" ? notStartedAgents : (effProjFilter == "in_progress" ? inProgressAgents : doneAgents)
        let q = projQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shownAgents = q.isEmpty ? baseAgents : baseAgents.filter { ag in
            ag.title.lowercased().contains(q) || ag.harness.lowercased().contains(q)
                || ag.tasks.contains { "\($0.title) \($0.displayTitle) #\($0.id)".lowercased().contains(q) }
        }
        let shownTaskCount = shownAgents.reduce(0) { $0 + CalmRailModel.filterVisibleSessionTasks($1.tasks).count }
        let summaryText = shownAgents.isEmpty ? "No agents or tasks" : "\(shownAgents.count) \(shownAgents.count == 1 ? "agent" : "agents"), \(shownTaskCount) \(shownTaskCount == 1 ? "task" : "tasks")"
        return VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(label).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                Spacer(minLength: 8)
                if !projTabs.isEmpty {
                    HStack(spacing: 2) {
                        ForEach(Array(projTabs.enumerated()), id: \.element.id) { idx, tab in
                            let baseLbl = tab.label.components(separatedBy: " (").first ?? tab.label
                            quietFilterTab(tab.label, active: effProjFilter == tab.id) { projFilter = tab.id; CalmRailModel.saveTaskFilter(tab.id, for: scopeKey) }
                                .help("\(baseLbl) (⌘\(idx + 1))")
                        }
                    }
                }
                rightPanelToggleButton()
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
                if shownAgents.isEmpty {
                    Card { Text(CalmRailModel.taskFilterEmptyMessage(for: effProjFilter)).font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                } else {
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
                                    statusIcon: CalmRailModel.agentStatusGlyph(for: ag),
                                    title: ag.title,
                                    right: rm.text,
                                    exception: rm.isException,
                                    alert: rm.isAlert
                                ) { openAgent(sessionKey: ag.id, focusTaskId: ag.representative.id) }
                            }
                        }
                    }
                }
            }
        }
    }

    func agentCanvas(sessionKey: String, focusTaskId: Int) -> some View {
        let resolvedKey = s.allTasks.first(where: { $0.id == focusTaskId && !$0.isOwnerTask })?.groupKey ?? sessionKey
        let rawTasks = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && ($0.groupKey == resolvedKey || $0.groupKey == sessionKey) }
        let sessTasks = IdeStore.sortPanelTasks(rawTasks)
        let fallback = s.allTasks.first(where: { $0.id == focusTaskId && !$0.isOwnerTask }) ?? (s.loadedTask?.id == focusTaskId && s.loadedTask?.isOwnerTask == false ? s.loadedTask : nil) ?? s.task
        let item = sessTasks.first(where: { $0.id == focusTaskId }) ?? sessTasks.first(where: { $0.countsAsWaiting }) ?? sessTasks.first(where: { $0.status == "working" }) ?? sessTasks.first ?? fallback
        let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
        let projLabel = CalmRailModel.projectLabel(for: slug, projects: s.projects)
        let agentTitle = CalmRailModel.stableSessionTitle(for: sessTasks, fallback: item)
        let isFolderNamed = CalmRailModel.isNamedProject(slug)
            && (CalmRailModel.projectHasFolder(slug, projects: s.projects)
                || !s.projects.contains { $0.slug.caseInsensitiveCompare(slug) == .orderedSame })
        return agentSessionBody(
            agentTitle: isFolderNamed ? projLabel : agentTitle,
            projSlug: slug,
            projLabel: projLabel,
            isNamedProjectLead: isFolderNamed,
            item: item,
            sessTasks: sessTasks,
            sortedSubs: SubagentItem.sorted(s.subagents)
        )
    }

    func rightPanelToggleButton(ownerWaiting: Int = 0, activeSubs: Int = 0) -> some View {
        Button { s.rightPanelOpen.toggle() } label: {
            HStack(spacing: 5) {
                Image(systemName: "sidebar.right").font(.system(size: 12.5, weight: .medium))
                if ownerWaiting > 0 { Text("Waiting (\(ownerWaiting))").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.honey) }
                else if activeSubs > 0 { Text("\(activeSubs)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.honey) }
            }
            .foregroundStyle(s.rightPanelOpen ? Ink.honey : Ink.muted).padding(.horizontal, 8).frame(height: 28)
            .background(s.rightPanelOpen ? Ink.honeyBg : Ink.card, in: RoundedRectangle(cornerRadius: 7))
            .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(s.rightPanelOpen ? Ink.honey.opacity(0.45) : Ink.line))
        }.buttonStyle(HandPlain()).handCursor().help(s.rightPanelOpen ? "Hide right panel (⌘\\)" : "Toggle right panel (⌘\\)")
    }

    func agentSessionBody(
        agentTitle: String,
        projSlug slug: String,
        projLabel: String,
        isNamedProjectLead: Bool,
        item: TaskItem?,
        sessTasks: [TaskItem],
        sortedSubs: [SubagentItem]
    ) -> some View {
        let activeSubs = sortedSubs.filter(\.isWorking)
        let ownerWaitingSubs = sortedSubs.filter(\.isOwnerWaiting)
        let projItem = s.projects.first(where: { $0.slug.caseInsensitiveCompare(slug) == .orderedSame })
        let rt = CalmRailModel.sessionRuntimeStatus(for: item, tasks: sessTasks, activeSubsCount: activeSubs.count, project: projItem, vmConnected: s.vmConnected)
        let visibleSessionTasks = CalmRailModel.filterVisibleSessionTasks(sessTasks)
        let waitingTasks = visibleSessionTasks.filter { $0.countsAsWaiting }
        let scopeKey = isNamedProjectLead ? "proj:\(slug.lowercased())" : "sess:\(item?.groupKey ?? "")"
        let notStartedTasks = visibleSessionTasks.filter { CalmRailModel.isTaskNotStarted($0, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects) }
        let inProgressTasks = visibleSessionTasks.filter { CalmRailModel.isTaskInProgress($0, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects) }
        let doneTasks = visibleSessionTasks.filter { CalmRailModel.isTaskDone($0) }
        let unreadDoneTasks = visibleSessionTasks.filter { CalmRailModel.isTaskUnreadDone($0) }
        let unreadDoneCount = max(unreadDoneTasks.count, isNamedProjectLead ? (projItem?.unreadDoneCount ?? 0) : 0)
        let isTransferringThis = item != nil && transferringId == item?.id
        let filterTabs = CalmRailModel.taskFilterTabs(notStarted: notStartedTasks.count, inProgress: inProgressTasks.count, unread: unreadDoneTasks.count, done: doneTasks.count)
        let effTaskFilter = CalmRailModel.effectiveTaskFilter(current: agentTaskFilter, tabs: filterTabs)
        let filteredTasks = visibleSessionTasks.filter { CalmRailModel.matchesTaskFilter($0, filter: effTaskFilter, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects) }
        let orderedTasks = effTaskFilter == "done" ? CalmRailModel.sortDoneTasks(filteredTasks) : filteredTasks
        let threadGroups = CalmRailModel.groupFollowUpThreads(orderedTasks, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, expandedSet: expandedThreads, collapsedSet: collapsedThreads)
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
                if isTransferringThis {
                    HStack(spacing: 5) {
                        Spinner()
                        Text(transferStageText.isEmpty ? "Transferring to Cloud…" : transferStageText).font(Ink.metaFont(.medium)).lineLimit(1)
                    }
                    .foregroundStyle(Ink.honey)
                    .padding(.horizontal, 8).frame(height: 22)
                    .background(Ink.honeyBg, in: Capsule())
                    .overlay(Capsule().strokeBorder(Ink.honey.opacity(0.35)))
                    .fixedSize()
                } else {
                    runtimeStatusBadge(rt)
                }
                Spacer(minLength: 8)
                if let item {
                    HStack(spacing: 2) {
                        tabButton("Tasks", on: agentTab == .tasks) { agentTab = .tasks; s.sessionTab = .tasks }
                        tabButton("Logs", on: agentTab == .logs) { s.focusLogId = 0; agentTab = .logs; s.sessionTab = .activity; s.refreshChat() }
                    }.padding(3).background(Ink.card, in: Capsule())
                    transferButton(for: item)
                }
                rightPanelToggleButton(ownerWaiting: ownerWaitingSubs.count, activeSubs: activeSubs.count)
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if let item {
                if agentTab == .logs {
                    ChatHistoryDropHost(s: s, onQuote: addQuote, attach: addAttach, failed: { s.statusNote = "Couldn't read dropped picture" })
                } else {
                    centeredCanvas {
                        if !isNamedProjectLead {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(agentTitle).font(Ink.titleFont).foregroundStyle(Ink.text).textSelection(.enabled)
                                let parts = [
                                    item.harness,
                                    "\(visibleSessionTasks.count) \(visibleSessionTasks.count == 1 ? "task" : "tasks")",
                                    waitingTasks.isEmpty ? "" : "\(waitingTasks.count) waiting",
                                    activeSubs.isEmpty ? "" : "\(activeSubs.count) running \(activeSubs.count == 1 ? "subagent" : "subagents")",
                                ].filter { !$0.isEmpty }
                                Text(parts.joined(separator: ", ")).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                            }
                        }
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 8) {
                                if !filterTabs.isEmpty {
                                    HStack(spacing: 2) {
                                        ForEach(Array(filterTabs.enumerated()), id: \.element.id) { idx, tab in
                                            let baseLbl = tab.label.components(separatedBy: " (").first ?? tab.label
                                            HStack(spacing: 4) {
                                                quietFilterTab(tab.label, active: effTaskFilter == tab.id) { agentTaskFilter = tab.id; CalmRailModel.saveTaskFilter(tab.id, for: scopeKey) }
                                                    .help("\(baseLbl) (⌘\(idx + 1))")
                                                if tab.id == "done" && unreadDoneCount > 0 {
                                                    HStack(spacing: 3) {
                                                        Circle().fill(Ink.good).frame(width: 5.5, height: 5.5)
                                                        Text("\(unreadDoneCount)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.good)
                                                    }.padding(.trailing, 4)
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    Text("Tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                    Text("\(visibleSessionTasks.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                }
                                Spacer()
                                if unreadDoneCount >= 2 {
                                    Button {
                                        let ids = unreadDoneTasks.map(\.id)
                                        if isNamedProjectLead && !slug.isEmpty {
                                            s.markAllDoneTasksRead(projectSlug: slug, taskIds: ids.isEmpty ? nil : ids)
                                        } else if item.agentId > 0 {
                                            s.markAllDoneTasksRead(projectSlug: slug.isEmpty ? nil : slug, agentId: item.agentId, taskIds: ids.isEmpty ? nil : ids)
                                        } else {
                                            s.markAllDoneTasksRead(taskIds: ids)
                                        }
                                    } label: {
                                        Text("Mark all read").font(Ink.metaFont(.medium))
                                            .foregroundStyle(Ink.muted)
                                            .padding(.horizontal, 6).frame(height: 22)
                                            .contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor().help("Mark all completed tasks as read")
                                }
                            }
                            let shownGroups = Array(threadGroups.prefix(taskVisibleLimit))
                            LazyCard {
                                if !ownerWaitingSubs.isEmpty {
                                    let n = ownerWaitingSubs.count
                                    let targetSub = ownerWaitingSubs[0]
                                    HStack(spacing: 10) {
                                        Circle().fill(Ink.honey).frame(width: 6, height: 6)
                                        Text(n == 1 ? "1 subagent waiting for your reply" : "\(n) subagents waiting for your reply")
                                            .font(Ink.bodyFont(.medium))
                                            .foregroundStyle(Ink.text)
                                            .lineLimit(1)
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                        Button {
                                            s.rightPanelOpen = true
                                            s.rightPanelTab = .subagents
                                            s.openSubagentHistory(targetSub, parentTaskId: item.id)
                                        } label: {
                                            Text("Open subagent")
                                                .font(Ink.metaFont(.medium))
                                                .foregroundStyle(Ink.honey)
                                        }.buttonStyle(HandPlain()).handCursor()
                                    }
                                    .padding(.horizontal, 16)
                                    .frame(minHeight: 42)
                                    if !shownGroups.isEmpty { Hair() }
                                }
                                if threadGroups.isEmpty && ownerWaitingSubs.isEmpty {
                                    Text(CalmRailModel.taskFilterEmptyMessage(for: effTaskFilter)).font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                                }
                                ForEach(Array(shownGroups.enumerated()), id: \.element.id) { idx, grp in
                                    if idx > 0 { Hair() }
                                    CalmRailThreadGroupView(
                                        group: grp, s: s, sortedSubs: sortedSubs,
                                        keepUnreadIds: $keepUnreadIds,
                                        expandedThreads: $expandedThreads,
                                        collapsedThreads: $collapsedThreads,
                                        onOpenTask: { openTask($0) }
                                    )
                                }
                                if threadGroups.count > taskVisibleLimit {
                                    Hair()
                                    Button { taskVisibleLimit += 60 } label: {
                                        HStack {
                                            Spacer()
                                            Text("Show more (\(threadGroups.count - taskVisibleLimit) remaining)")
                                                .font(Ink.metaFont(.medium))
                                                .foregroundStyle(Ink.muted)
                                            Spacer()
                                        }
                                        .frame(minHeight: 40)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(HandPlain()).handCursor()
                                }
                            }
                        }
                    }
                }
            } else if isNamedProjectLead {
                centeredCanvas {
                    Card {
                        Text("No agent tasks in \(projLabel) yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                    }
                }
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading agent session…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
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
                rightPanelToggleButton()
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if let item {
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

@MainActor private final class CalmRailShortcutBox { var canFilt = false, canRev = false; var onFilt: (Int) -> Void = { _ in }, onRev: () -> Void = {}, onFocus: () -> Void = {}, onPanel: () -> Void = {} }
private struct CalmRailShortcutsModifier: ViewModifier {
    let canSwitchFilter, canReviewUnread: Bool; let onSwitchFilter: (Int) -> Void, onReviewUnread: () -> Void, onFocusComposer: () -> Void, onToggleRightPanel: () -> Void
    @State private var monitor: Any? = nil; @State private var box = CalmRailShortcutBox()
    func body(content: Content) -> some View {
        let _ = { box.canFilt = canSwitchFilter; box.canRev = canReviewUnread; box.onFilt = onSwitchFilter; box.onRev = onReviewUnread; box.onFocus = onFocusComposer; box.onPanel = onToggleRightPanel }()
        content.onAppear {
            guard monitor == nil else { return }; let b = box
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
                let m = ev.modifierFlags.intersection([.command, .option, .control, .shift]), ch = ev.charactersIgnoringModifiers?.lowercased() ?? ""
                return MainActor.assumeIsolated {
                    guard NSApp.keyWindow == NSApp.mainWindow || NSApp.mainWindow == nil else { return false }
                    if m == .command, b.canFilt, let idx = ["1": 0, "2": 1, "3": 2][ch] {
                        if let r = NSApp.keyWindow?.firstResponder, (r as? NSTextView)?.isEditable == true || (r as? NSTextField)?.isEditable == true { return false }
                        b.onFilt(idx); return true
                    }
                    if m == .command && ch == "\\" && b.canRev { b.onPanel(); return true }
                    if m == [.command, .shift] && ch == "u" && b.canRev { b.onRev(); return true }
                    if m == [.command, .shift] && ch == "r" { b.onFocus(); return true }
                    return false
                } ? nil : ev
            }
        }.onDisappear { if let m = monitor { NSEvent.removeMonitor(m); monitor = nil } }
    }
}
