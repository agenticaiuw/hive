import SwiftUI

struct CalmRailProjectSummary: Identifiable, Equatable {
    var id: String { slug.isEmpty ? "_general" : slug }
    let slug, label: String
    let path: String
    let totalCount, waitingCount, activeCount, doneCount, unreadDoneCount: Int
    let latestUpdated: Int64
    let lastOutcomeAt: Int64
    let createdAt: Int64
    let focusTaskId: Int?
    let focusTask: TaskItem?
    let isCloud: Bool

    init(slug: String, label: String, path: String = "", totalCount: Int, waitingCount: Int, activeCount: Int, doneCount: Int, unreadDoneCount: Int, latestUpdated: Int64, focusTaskId: Int?, focusTask: TaskItem?, isCloud: Bool, lastOutcomeAt: Int64 = 0, createdAt: Int64 = 0) {
        self.slug = slug; self.label = label; self.path = path
        self.totalCount = totalCount; self.waitingCount = waitingCount; self.activeCount = activeCount
        self.doneCount = doneCount; self.unreadDoneCount = unreadDoneCount; self.latestUpdated = latestUpdated
        self.lastOutcomeAt = lastOutcomeAt; self.createdAt = createdAt
        self.focusTaskId = focusTaskId; self.focusTask = focusTask; self.isCloud = isCloud
    }
}

struct CalmRailAgentSession: Identifiable, Equatable {
    let id: String
    let title: String
    let harness: String
    let projectSlug: String
    let representative: TaskItem
    let tasks: [TaskItem]
    let waitingCount: Int
    let workingCount: Int
    let activeCount: Int
    let doneCount: Int
    let unreadDoneCount: Int
    let hasError: Bool
    let hasView: Bool
    let latestUpdated: Int64
    let lastOutcomeAt: Int64
    let createdAt: Int64

    init(id: String, title: String, harness: String, projectSlug: String, representative: TaskItem, tasks: [TaskItem], waitingCount: Int, workingCount: Int, activeCount: Int, doneCount: Int, unreadDoneCount: Int, hasError: Bool, hasView: Bool, latestUpdated: Int64, lastOutcomeAt: Int64 = 0, createdAt: Int64 = 0) {
        self.id = id; self.title = title; self.harness = harness; self.projectSlug = projectSlug
        self.representative = representative; self.tasks = tasks
        self.waitingCount = waitingCount; self.workingCount = workingCount; self.activeCount = activeCount
        self.doneCount = doneCount; self.unreadDoneCount = unreadDoneCount
        self.hasError = hasError; self.hasView = hasView; self.latestUpdated = latestUpdated
        self.lastOutcomeAt = lastOutcomeAt; self.createdAt = createdAt
    }
}

struct CalmRailViewEntry: Identifiable, Equatable {
    let id, title, meta, body: String
    let updated: Int64
}

struct CalmRailViewCollection: Identifiable, Equatable {
    let id, label, kbTab: String
    let items: [CalmRailViewEntry]
    var count: Int { items.count }
}

struct CalmRailRowMeta: Equatable {
    let title, rightText: String
    let isException, isAlert: Bool
    var durationText: String = ""
}

struct CalmRailProjectLead: Equatable {
    let slug, label: String
    let leadAgent: CalmRailAgentSession?
    let secondarySubagents: [SubagentItem]
}

extension CalmRailModel {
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
        project: ProjectItem? = nil,
        vmConnected: Bool = false
    ) -> RuntimeStatus {
        let all = item.map { t in tasks.contains(where: { $0.id == t.id }) ? tasks : [t] + tasks } ?? tasks
        let itemDev = item?.device.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let rawDev = !itemDev.isEmpty ? itemDev : (all.lazy
            .map { $0.device.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty } ?? "")
        let low = rawDev.lowercased()
        let normTarget: (TaskItem) -> String = { $0.executionTarget.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        let activePool = all.filter { ["working", "needs", "open", "queued"].contains($0.status) }
        let explicitTarget: String = {
            if let item {
                let t = normTarget(item)
                if !t.isEmpty { return t }
            }
            if let act = activePool.map(normTarget).first(where: { !$0.isEmpty }) { return act }
            return all.map(normTarget).first(where: { !$0.isEmpty }) ?? ""
        }()
        let activeTargetsVm = explicitTarget == "vm" || explicitTarget == "cloud"
            || activePool.contains { let et = normTarget($0); return et == "vm" || et == "cloud" }
        let isExt = !activeTargetsVm && (item?.isExternalSession == true || all.contains(where: \.isExternalSession))
        let normNodes = (project?.defaultNodes ?? []).map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        let projHasVm = normNodes.contains("vm") || normNodes.contains("cloud")
        let projHasMac = normNodes.contains("mac") || normNodes.contains("local")

        let location: String
        let isCloud: Bool
        let iconName: String
        if explicitTarget == "mac" {
            isCloud = false; location = "Mac"; iconName = "laptopcomputer"
        } else if explicitTarget == "windows" || explicitTarget == "win" {
            isCloud = false; location = "Windows"; iconName = "desktopcomputer"
        } else if explicitTarget == "vm" || explicitTarget == "cloud" {
            isCloud = true; iconName = "cloud"
            let hasArrow = rawDev.contains("→") || rawDev.contains("->")
            if hasArrow && (low.contains("mac") || low.contains("imac")) {
                location = "Cloud + Mac"
            } else if hasArrow && (low.contains("win") || low.contains("this pc")) {
                location = "Cloud + Windows"
            } else {
                location = "Cloud"
            }
        } else if isExt {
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
        } else if projHasVm && projHasMac {
            isCloud = true; location = "Cloud + Mac"; iconName = "cloud"
        } else if projHasVm {
            isCloud = true; location = "Cloud"; iconName = "cloud"
        } else if projHasMac {
            isCloud = false; location = "Mac"; iconName = "laptopcomputer"
        } else if let p = project, !p.vmPath.isEmpty && p.path.isEmpty {
            isCloud = true; location = "Cloud"; iconName = "cloud"
        } else if let p = project, !p.path.isEmpty && !vmConnected {
            isCloud = false; location = "Mac"; iconName = "laptopcomputer"
        } else if vmConnected {
            isCloud = true; location = "Cloud"; iconName = "cloud"
        } else {
            isCloud = false; location = ""; iconName = "laptopcomputer"
        }

        let hasWorking = all.contains { $0.status == "working" } || activeSubsCount > 0
        let hasError = all.contains { $0.status == "needs" && !$0.isPausedNonOwner && $0.effectiveNeedsIsError }
        let hasWaiting = all.contains { $0.countsAsWaiting }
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

    private static func normalizedProjectPath(_ raw: String) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return "" }
        let exp = (t.hasPrefix("~") ? (t as NSString).expandingTildeInPath : t).replacingOccurrences(of: "\\", with: "/")
        let stripped = exp.count > 1 ? exp.trimmingCharacters(in: CharacterSet(charactersIn: "/")) : exp
        return (exp.hasPrefix("/") ? "/\(stripped)" : stripped).lowercased()
    }

    private static func isPathLikeSlug(_ s: String) -> Bool {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.contains("/") || t.contains("\\") || t.hasPrefix("~")
    }

    private static func leafName(of raw: String) -> String {
        let norm = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        return norm.split(separator: "/").last.map(String.init) ?? ""
    }

    /// Deduplicates duplicate project rows (e.g. `hive` alongside `/Users/.../hive` or `~/hive` or two rows sharing the same path/vmPath).
    static func deduplicatedProjects(_ projects: [ProjectItem]) -> (list: [ProjectItem], aliasToSlug: [String: String]) {
        guard !projects.isEmpty else { return ([], [:]) }
        let ordered = projects.enumerated().sorted { a, b in
            let ap = isPathLikeSlug(a.element.slug) ? 1 : 0, bp = isPathLikeSlug(b.element.slug) ? 1 : 0
            if ap != bp { return ap < bp }
            let aa = a.element.status.lowercased() == "archived" ? 1 : 0, ba = b.element.status.lowercased() == "archived" ? 1 : 0
            if aa != ba { return aa < ba }
            let al = a.element.leadAgentId > 0 ? 0 : 1, bl = b.element.leadAgentId > 0 ? 0 : 1
            if al != bl { return al < bl }
            return a.offset < b.offset
        }.map(\.element)
        var canon: [ProjectItem] = [], bySlug: [String: Int] = [:], byPath: [String: Int] = [:], aliasToSlug: [String: String] = [:]
        for p in ordered {
            let rawSlug = p.slug.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !rawSlug.isEmpty else { continue }
            let lowSlug = rawSlug.lowercased(), pPath = normalizedProjectPath(p.path), pVm = normalizedProjectPath(p.vmPath)
            let slugPath = isPathLikeSlug(rawSlug) ? normalizedProjectPath(rawSlug) : ""
            let slugLeaf = isPathLikeSlug(rawSlug) ? leafName(of: rawSlug).lowercased() : ""
            let hitIdx: Int? = bySlug[lowSlug]
                ?? (!pPath.isEmpty ? byPath[pPath] : nil)
                ?? (!pVm.isEmpty ? byPath[pVm] : nil)
                ?? (!slugPath.isEmpty ? byPath[slugPath] : nil)
                ?? (!slugLeaf.isEmpty ? bySlug[slugLeaf] : nil)
            if let idx = hitIdx {
                var cur = canon[idx]
                let mergedPath = !cur.path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? cur.path : p.path
                let mergedVm = !cur.vmPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? cur.vmPath : p.vmPath
                let mergedNodes = cur.defaultNodes.isEmpty ? p.defaultNodes : cur.defaultNodes
                let mergedWait: Int? = (cur.serverWaitingCount != nil || p.serverWaitingCount != nil) ? max(cur.serverWaitingCount ?? 0, p.serverWaitingCount ?? 0) : nil
                cur = ProjectItem(
                    slug: cur.slug, title: !cur.title.isEmpty ? cur.title : p.title, path: mergedPath,
                    status: cur.status.lowercased() == "archived" && p.status.lowercased() != "archived" ? p.status : cur.status,
                    leadAgentId: cur.leadAgentId > 0 ? cur.leadAgentId : p.leadAgentId,
                    leadTaskId: cur.leadTaskId > 0 ? cur.leadTaskId : p.leadTaskId,
                    hasFolder: cur.hasFolder || p.hasFolder, vmPath: mergedVm, defaultNodes: mergedNodes,
                    doneCount: max(cur.doneCount, p.doneCount), unreadDoneCount: max(cur.unreadDoneCount, p.unreadDoneCount),
                    subagentOwnerWaitingCount: max(cur.subagentOwnerWaitingCount, p.subagentOwnerWaitingCount),
                    serverWaitingCount: mergedWait,
                    lastOutcomeAt: max(cur.lastOutcomeAt, p.lastOutcomeAt),
                    createdAt: cur.createdAt > 0 && p.createdAt > 0 ? min(cur.createdAt, p.createdAt) : max(cur.createdAt, p.createdAt)
                )
                canon[idx] = cur
                aliasToSlug[lowSlug] = cur.slug
                if !pPath.isEmpty { byPath[pPath] = idx; aliasToSlug[pPath] = cur.slug }
                if !pVm.isEmpty { byPath[pVm] = idx; aliasToSlug[pVm] = cur.slug }
                if !slugPath.isEmpty { byPath[slugPath] = idx; aliasToSlug[slugPath] = cur.slug }
            } else {
                let idx = canon.count; canon.append(p)
                bySlug[lowSlug] = idx; aliasToSlug[lowSlug] = rawSlug
                let lowTitle = p.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if !lowTitle.isEmpty, aliasToSlug[lowTitle] == nil { aliasToSlug[lowTitle] = rawSlug }
                if !pPath.isEmpty { byPath[pPath] = idx; aliasToSlug[pPath] = rawSlug }
                if !pVm.isEmpty { byPath[pVm] = idx; aliasToSlug[pVm] = rawSlug }
                if !slugPath.isEmpty { byPath[slugPath] = idx; aliasToSlug[slugPath] = rawSlug }
            }
        }
        return (canon, aliasToSlug)
    }

    struct ProjectLookup {
        let list: [ProjectItem]
        let aliasToSlug: [String: String]
        let byLowSlug: [String: ProjectItem]
        let folderLowSlugs: Set<String>
    }

    private static var cachedLookupInput: [ProjectItem] = []
    private static var cachedLookupValue = ProjectLookup(list: [], aliasToSlug: [:], byLowSlug: [:], folderLowSlugs: [])
    private static var cachedSubMapEntries: [(tasks: [TaskItem], subs: [SubagentItem], projects: [ProjectItem], map: [Int: SubagentItem])] = []

    static func sameArrayStorage<T>(_ a: [T], _ b: [T]) -> Bool {
        guard a.count == b.count else { return false }
        if a.isEmpty { return true }
        let pa = a.withUnsafeBufferPointer(\.baseAddress), pb = b.withUnsafeBufferPointer(\.baseAddress)
        return pa != nil && pa == pb
    }

    static func projectLookup(for projects: [ProjectItem]) -> ProjectLookup {
        if sameArrayStorage(projects, cachedLookupInput) || projects == cachedLookupInput { return cachedLookupValue }
        let dedup = deduplicatedProjects(projects)
        var byLow: [String: ProjectItem] = [:], folders: Set<String> = []
        byLow.reserveCapacity(dedup.list.count)
        for p in dedup.list where !p.slug.isEmpty {
            let low = p.slug.lowercased()
            if byLow[low] == nil { byLow[low] = p }
            if p.hasFolder { folders.insert(low) }
        }
        let built = ProjectLookup(list: dedup.list, aliasToSlug: dedup.aliasToSlug, byLowSlug: byLow, folderLowSlugs: folders)
        cachedLookupInput = projects; cachedLookupValue = built
        return built
    }

    static func canonicalProjectSlug(_ raw: String, lookup: ProjectLookup) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isNamedProject(trimmed) else { return "" }
        let low = trimmed.lowercased()
        if let hit = lookup.aliasToSlug[low] { return hit }
        if isPathLikeSlug(trimmed) {
            let normP = normalizedProjectPath(trimmed)
            if !normP.isEmpty, let hit = lookup.aliasToSlug[normP] { return hit }
            let base = leafName(of: trimmed)
            if !base.isEmpty { return lookup.aliasToSlug[base.lowercased()] ?? base }
        }
        return trimmed
    }

    static func canonicalProjectSlug(_ raw: String, projects: [ProjectItem]) -> String {
        canonicalProjectSlug(raw, lookup: projectLookup(for: projects))
    }

    /// Only actively executing tasks (`working`) count as Active/running (never `open`, `queued`, `needs`, `idle`, or `waiting_on`).
    static let activeAgentStatuses: Set<String> = ["working"]

    static func isNamedProject(_ slug: String) -> Bool {
        let s = slug.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !s.isEmpty && s != "general" && s != "_general" && s != "scratch"
    }

    static func isHealthyExternalProjectTask(_ task: TaskItem) -> Bool {
        task.mode == "external" && !(task.status == "needs" && task.effectiveNeedsIsError)
    }

    static func isLocalExternalProjectTask(_ task: TaskItem) -> Bool {
        guard isHealthyExternalProjectTask(task) else { return false }
        let et = task.executionTarget.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return et != "vm" && et != "cloud"
    }

    static func selectPrimaryProjectLead(from agents: [CalmRailAgentSession], storedLeadAgentId: Int) -> CalmRailAgentSession? {
        guard !agents.isEmpty else { return nil }
        @MainActor func tier(_ ag: CalmRailAgentSession) -> Int {
            let active = ag.workingCount > 0 || ag.waitingCount > 0
            let localExt = ag.tasks.contains { isLocalExternalProjectTask($0) }
            let stored = storedLeadAgentId > 0 && ag.tasks.contains { $0.agentId == storedLeadAgentId }
            if active && localExt { return 0 }
            if active && stored { return 1 }
            if stored { return 2 }
            if active { return 3 }
            if localExt { return 4 }
            return 5
        }
        return agents.min { a, b in
            let ta = tier(a), tb = tier(b)
            if ta != tb { return ta < tb }
            if a.workingCount != b.workingCount { return a.workingCount > b.workingCount }
            if a.waitingCount != b.waitingCount { return a.waitingCount > b.waitingCount }
            if a.latestUpdated != b.latestUpdated { return a.latestUpdated > b.latestUpdated }
            if a.lastOutcomeAt != b.lastOutcomeAt { return a.lastOutcomeAt > b.lastOutcomeAt }
            return a.id < b.id
        }
    }

    static func alignedProjectUnreadDoneCount(
        visibleDone: Int,
        visibleUnread: Int,
        hiddenSiblingDone: Int,
        hiddenSiblingUnread: Int,
        serverDoneCount: Int,
        serverUnreadDoneCount: Int
    ) -> Int {
        let unloadedDone = max(0, serverDoneCount - (visibleDone + hiddenSiblingDone))
        let adjustedServerUnread = max(0, serverUnreadDoneCount - hiddenSiblingUnread)
        return visibleUnread + min(max(0, adjustedServerUnread - visibleUnread), unloadedDone)
    }

    static func isSecondaryProjectSubagent(_ task: TaskItem, lookup: ProjectLookup) -> Bool {
        guard !task.isOwnerTask, !isHealthyExternalProjectTask(task) else { return false }
        let canon = canonicalProjectSlug(task.project, lookup: lookup)
        guard isNamedProject(canon), let proj = lookup.byLowSlug[canon.lowercased()] else { return false }
        if proj.leadAgentId > 0, task.agentId > 0 { return task.agentId != proj.leadAgentId }
        if proj.leadTaskId > 0, task.agentId <= 0 { return task.id != proj.leadTaskId }
        return false
    }

    static func isSecondaryProjectSubagent(_ task: TaskItem, projects: [ProjectItem]) -> Bool {
        isSecondaryProjectSubagent(task, lookup: projectLookup(for: projects))
    }

    static func buildProjectLead(
        slug: String,
        allTasks: [TaskItem],
        projects: [ProjectItem],
        liveSubagents: [SubagentItem] = []
    ) -> CalmRailProjectLead {
        let pl = projectLookup(for: projects)
        let canon = canonicalProjectSlug(slug, lookup: pl)
        let label = projectLabel(for: canon, lookup: pl)
        let rows = allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs")
                && canonicalProjectSlug($0.project, lookup: pl) == canon
        }
        let liveBacked = activeSubagentTaskMap(allTasks: allTasks, subagents: liveSubagents, projects: projects, lookup: pl)
        let built = buildProjectAgents(rows, projects: projects, allTasks: allTasks, subagents: liveSubagents, lookup: pl, backedMap: liveBacked)
        let agents = built.agents
        guard !agents.isEmpty else {
            return CalmRailProjectLead(slug: canon, label: label, leadAgent: nil, secondarySubagents: SubagentItem.sorted(liveSubagents))
        }
        let storedLeadAid = pl.byLowSlug[canon.lowercased()]?.leadAgentId ?? 0
        let chosen = selectPrimaryProjectLead(from: agents, storedLeadAgentId: storedLeadAid) ?? agents[0]
        let leadTitle = isNamedProject(canon) ? label : chosen.title
        var seenLeadIds = Set(chosen.tasks.filter { !$0.isOwnerTask }.map(\.id))
        var mergedLeadTasks = chosen.tasks.filter { !$0.isOwnerTask }
        for ag in agents where ag.id != chosen.id {
            for t in ag.tasks where !t.isOwnerTask && isHealthyExternalProjectTask(t) && seenLeadIds.insert(t.id).inserted {
                mergedLeadTasks.append(t)
            }
        }
        let sortedLeadTasks = IdeStore.sortPanelTasks(mergedLeadTasks)
        let secondary: [SubagentItem] = agents.filter { ag in
            ag.id != chosen.id && ag.tasks.contains { !isHealthyExternalProjectTask($0) }
        }.map { ag in
            let rep = ag.representative
            let sid = rep.agentId > 0 ? "agent-\(rep.agentId)" : "task-\(rep.id)"
            let st = ag.hasError ? "error" : (ag.workingCount > 0 ? "working" : (ag.waitingCount > 0 ? "needs" : rep.status))
            let summary = rep.outcome.isEmpty ? rep.progress : rep.outcome
            let hasNeedContext = !rep.why.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !rep.need.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || rep.hasPendingApproval
            let isEmptyPausedNeeds = st == "needs" && !ag.hasError && !hasNeedContext
            let effNeedsKind = ag.hasError ? (rep.needsKind.isEmpty ? "error" : rep.needsKind) : (isEmptyPausedNeeds ? "paused" : rep.needsKind)
            return SubagentItem(
                id: sid,
                kind: "project_subagent",
                name: ag.title.isEmpty ? "Subagent" : ag.title,
                status: st,
                prompt: rep.title,
                summary: summary,
                activity: summary,
                device: "",
                model: rep.agentModel,
                effort: rep.agentEffort,
                taskId: rep.id,
                updated: ag.latestUpdated,
                hasHistory: true,
                needsKind: effNeedsKind,
                needsIsError: rep.effectiveNeedsIsError,
                why: rep.why,
                need: rep.need,
                humanRequired: rep.isOwnerWaitingTask && !isEmptyPausedNeeds,
                startedAt: rep.startedAt,
                at: rep.at
            )
        }
        let mergedSubs = mergeProjectSubagents(live: liveSubagents, secondary: secondary)
        let mergedBacked = activeSubagentTaskMap(allTasks: allTasks, subagents: mergedSubs, projects: projects, lookup: pl)
        let visibleLead = filterVisibleSessionTasks(sortedLeadTasks, allTasks: allTasks, subagents: mergedSubs, projects: projects, backedMap: mergedBacked)
        let leadInProg = inProgressTaskIds(from: visibleLead, allTasks: allTasks, subagents: mergedSubs, projects: projects, backedMap: mergedBacked).count
        let normalizedLead = CalmRailAgentSession(
            id: chosen.id,
            title: leadTitle,
            harness: chosen.harness,
            projectSlug: canon,
            representative: chosen.representative,
            tasks: sortedLeadTasks,
            waitingCount: sortedLeadTasks.filter { $0.countsAsWaiting }.count,
            workingCount: leadInProg,
            activeCount: leadInProg,
            doneCount: sortedLeadTasks.filter { $0.status == "done" }.count,
            unreadDoneCount: sortedLeadTasks.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count,
            hasError: sortedLeadTasks.contains { $0.status == "needs" && !$0.isPausedNonOwner && $0.effectiveNeedsIsError },
            hasView: sortedLeadTasks.contains { $0.hasView },
            latestUpdated: sortedLeadTasks.reduce(chosen.latestUpdated) { max($0, $1.updated) },
            lastOutcomeAt: sortedLeadTasks.reduce(chosen.lastOutcomeAt) { max($0, $1.effectiveOutcomeAt) },
            createdAt: sortedLeadTasks.compactMap { $0.at > 0 ? $0.at : nil }.min() ?? chosen.createdAt
        )
        return CalmRailProjectLead(slug: canon, label: label, leadAgent: normalizedLead, secondarySubagents: mergedSubs)
    }

    static func mergeProjectSubagents(live: [SubagentItem], secondary: [SubagentItem]) -> [SubagentItem] {
        var byId: [String: SubagentItem] = [:]
        var taskIds: Set<Int> = []
        for s in live {
            byId[s.id] = s
            if s.taskId > 0 { taskIds.insert(s.taskId) }
        }
        for sec in secondary {
            if byId[sec.id] != nil { continue }
            if sec.taskId > 0 && taskIds.contains(sec.taskId) { continue }
            byId[sec.id] = sec
            if sec.taskId > 0 { taskIds.insert(sec.taskId) }
        }
        return SubagentItem.sorted(Array(byId.values))
    }
}

extension IdeStore {
    @discardableResult
    nonisolated static func reconcileLogDelivery(_ rows: inout [[String: Any]], deliveryState: [String: Any]) -> Bool {
        let queuedFromAt = (deliveryState["queued_from_at"] as? NSNumber)?.int64Value ?? 0
        let deliveredThroughId = (deliveryState["delivered_through_id"] as? NSNumber)?.intValue ?? 0
        let settled = deliveryState["settled_delivery"] as? String ?? ""
        let isExternal = !settled.isEmpty
        var changed = false
        for i in rows.indices {
            guard (rows[i]["who"] as? String) == "owner" else { continue }
            let rowAt = (rows[i]["at"] as? NSNumber)?.int64Value ?? 0
            let rowId = (rows[i]["id"] as? NSNumber)?.intValue ?? 0
            let stillQueued = queuedFromAt > 0 && rowAt >= max(0, queuedFromAt - 500) && (isExternal || rowId > deliveredThroughId)
            let want = stillQueued ? "queued" : settled
            let cur = rows[i]["delivery"] as? String ?? ""
            if cur != want {
                if want.isEmpty { rows[i].removeValue(forKey: "delivery") } else { rows[i]["delivery"] = want }
                changed = true
            }
        }
        return changed
    }

    func promptRenameTask(_ t: TaskItem, currentTitle: String? = nil) {
        guard t.id > 0 else { return }
        let seed = (currentTitle ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        renameDraft = seed.isEmpty ? (t.sessionTitle.isEmpty ? t.displayTitle : t.sessionTitle) : seed; pendingRename = t
    }
    func commitRenameTask() {
        guard let t = pendingRename else { return }; let next = renameDraft.trimmingCharacters(in: .whitespacesAndNewlines); pendingRename = nil
        guard !next.isEmpty else { return }
        let single = t.agentId <= 0 || tasks.filter { $0.agentId == t.agentId && $0.status != "dropped" && $0.mode != "checklist" }.count <= 1
        for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) {
            tasks[i].sessionTitle = next; if single && tasks[i].id == t.id && tasks[i].mode != "checklist" { tasks[i].title = next }
        }
        if loadedTask?.id == t.id { loadedTask?.sessionTitle = next; if single && loadedTask?.mode != "checklist" { loadedTask?.title = next } }
        Task { let r = await api("POST", "/api/tasks/\(t.id)/rename", body: ["title": next]) as? [String: Any]; flash(r?["ok"] as? Bool == true ? "Renamed session" : "Couldn’t rename session"); refreshState() }
    }
}

extension CalmRailModel {
    static func buildViews(objects: [ObjectItem], facts: [Fact], now: Int64) -> [CalmRailViewCollection] {
        let byK = Dictionary(grouping: objects.filter { $0.status != "archived" && $0.kind != "clarification_trajectory" }) { $0.kind }
        let known: Set<String> = ["life_goal", "note", "knowledge_node", "life_signal", "opportunity", "nudge", "relationships"]
        func oe(_ o: ObjectItem, _ m: String = "") -> CalmRailViewEntry {
            .init(
                id: "obj:\(o.id)",
                title: cleanTitle(o.title.isEmpty ? o.kind : o.title),
                meta: !m.isEmpty ? m : (!o.scope.isEmpty ? o.scope : (o.updated > 0 ? IdeStore.ago(now, o.updated) : "")),
                body: [o.summary, o.text].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty && $0 != o.title } ?? o.dataJson,
                updated: o.updated
            )
        }
        func fe(_ f: Fact) -> CalmRailViewEntry {
            .init(id: "fact:\(f.section):\(f.memId):\(f.id)", title: cleanTitle(f.key.isEmpty ? f.section : f.key), meta: f.group.isEmpty ? f.section : f.group, body: f.value, updated: f.origin.recordedAt)
        }
        let rest = byK.filter { !known.contains($0.key) }.values.flatMap { $0 }.sorted { $0.updated > $1.updated }.map { oe($0, $0.kind.replacingOccurrences(of: "_", with: " ")) }
        return [
            .init(id: "goals", label: "Goals", kbTab: "goals", items: (byK["life_goal"] ?? []).map { oe($0) }),
            .init(id: "notes", label: "Notes", kbTab: "notes", items: (byK["note"] ?? []).map { oe($0) }),
            .init(id: "knowledge", label: "Knowledge", kbTab: "facts", items: (byK["knowledge_node"] ?? []).map { oe($0) } + facts.filter { $0.section == "Facts" }.map(fe)),
            .init(id: "signals", label: "Life Signals", kbTab: "signals", items: (byK["life_signal"] ?? []).map { oe($0) }),
            .init(id: "opportunities", label: "Opportunities", kbTab: "opportunities", items: ((byK["opportunity"] ?? []) + (byK["nudge"] ?? [])).map { oe($0, $0.kind == "nudge" ? "Nudge" : "Opportunity") }),
            .init(id: "relationships", label: "Relationships", kbTab: "people", items: (byK["relationships"] ?? []).map { oe($0) } + facts.filter { $0.section == "Contacts" }.map(fe)),
            .init(id: "playbooks", label: "Playbooks & Facts", kbTab: "playbooks", items: facts.filter { $0.section == "Playbooks" }.map(fe) + rest),
        ]
    }
}

struct FollowUpThreadGroup: Identifiable, Equatable {
    var id: Int { rootKey }
    let rootKey: Int
    let parent: TaskItem
    let children: [TaskItem]
    let rolledGlyph: TaskStatusGlyph
    let defaultExpanded: Bool
    let expanded: Bool
}

extension CalmRailModel {
    // @synthesis: Replace multi-match activeBackingSubagentItem with strict 1:1 activeSubagentTaskMap claim per running subagent.
    static func activeSubagentTaskMap(allTasks: [TaskItem], subagents: [SubagentItem], projects: [ProjectItem], lookup: ProjectLookup? = nil) -> [Int: SubagentItem] {
        for entry in cachedSubMapEntries {
            if sameArrayStorage(allTasks, entry.tasks) && sameArrayStorage(subagents, entry.subs) && sameArrayStorage(projects, entry.projects) {
                return entry.map
            }
        }
        let pl = lookup ?? projectLookup(for: projects)
        let workingSubs = subagents.filter(\.isWorking)
        let hasWorkingDepSub = allTasks.contains { $0.status == "working" && ($0.isSubagentTask || isSecondaryProjectSubagent($0, lookup: pl)) }
        let map: [Int: SubagentItem]
        if workingSubs.isEmpty && !hasWorkingDepSub {
            map = [:]
        } else {
            var built: [Int: SubagentItem] = [:], claimedSubs: Set<String> = []
            let eligible = allTasks.filter { !isTaskDone($0) && $0.status != "dropped" && $0.status != "needs" && !$0.isSubagentTask && !$0.isOwnerTask }
            let byId = Dictionary(eligible.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            let orderedEligible = eligible.sorted { ($0.status == "working" ? 0 : 1, $0.id) < ($1.status == "working" ? 0 : 1, $1.id) }
            for sub in workingSubs {
                let subKey = sub.taskId > 0 ? "t:\(sub.taskId)" : "id:\(sub.id)"
                guard !claimedSubs.contains(subKey) else { continue }
                var claimedTid: Int? = sub.targetTaskIds.first(where: { byId[$0] != nil && built[$0] == nil })
                if claimedTid == nil, sub.taskId > 0 {
                    claimedTid = orderedEligible.first(where: { built[$0.id] == nil && $0.dependsOn.contains(sub.taskId) })?.id
                }
                if let tid = claimedTid { built[tid] = sub; claimedSubs.insert(subKey) }
            }
            if hasWorkingDepSub {
                let allById = Dictionary(allTasks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
                for t in orderedEligible where built[t.id] == nil && !t.dependsOn.isEmpty {
                    for did in t.dependsOn {
                        let depKey = "t:\(did)"
                        guard !claimedSubs.contains(depKey), let dep = allById[did], dep.status == "working",
                              (dep.isSubagentTask || isSecondaryProjectSubagent(dep, lookup: pl)) else { continue }
                        let nm = cleanTitle(dep.sessionTitle.isEmpty ? dep.title : dep.sessionTitle), liveText = dep.progress.isEmpty ? dep.homeDetail : dep.progress
                        built[t.id] = SubagentItem(id: "task:\(dep.id)", kind: "child_task", name: nm.isEmpty ? "Subagent" : nm, status: dep.status, prompt: dep.quote.isEmpty ? dep.title : dep.quote, summary: liveText, activity: liveText, device: dep.device, model: dep.agentModel, effort: dep.agentEffort, taskId: dep.id, updated: dep.updated, hasHistory: true, targetTaskIds: [t.id], startedAt: dep.startedAt, at: dep.at)
                        claimedSubs.insert(depKey)
                        break
                    }
                }
            }
            map = built
        }
        if cachedSubMapEntries.count >= 4 { cachedSubMapEntries.removeFirst() }
        cachedSubMapEntries.append((allTasks, subagents, projects, map))
        return map
    }

    static func activeBackingSubagentItem(for task: TaskItem, backedMap: [Int: SubagentItem]) -> SubagentItem? {
        guard !isTaskDone(task), task.status != "dropped", task.status != "needs" else { return nil }
        return backedMap[task.id]
    }

    static func activeBackingSubagent(for task: TaskItem, backedMap: [Int: SubagentItem]) -> (id: Int, name: String)? {
        guard let sub = activeBackingSubagentItem(for: task, backedMap: backedMap) else { return nil }
        return (sub.taskId > 0 ? sub.taskId : task.id, cleanTitle(sub.name.isEmpty ? sub.prompt : sub.name))
    }

    static func isSubagentBackedWorking(_ task: TaskItem, backedMap: [Int: SubagentItem]) -> Bool {
        activeBackingSubagentItem(for: task, backedMap: backedMap) != nil
    }

    static func activeBackingSubagentItem(for task: TaskItem, allTasks: [TaskItem], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> SubagentItem? {
        guard !isTaskDone(task), task.status != "dropped", task.status != "needs" else { return nil }
        if allTasks.isEmpty { return activeSubagentTaskMap(allTasks: [task], subagents: subagents, projects: projects)[task.id] }
        let map = activeSubagentTaskMap(allTasks: allTasks, subagents: subagents, projects: projects)
        if let hit = map[task.id] { return hit }
        guard !task.dependsOn.isEmpty || subagents.contains(where: { $0.isWorking && $0.targetTaskIds.contains(task.id) }) else { return nil }
        if !allTasks.contains(where: { $0.id == task.id }) {
            return activeSubagentTaskMap(allTasks: allTasks + [task], subagents: subagents, projects: projects)[task.id]
        }
        return nil
    }

    static func activeBackingSubagent(for task: TaskItem, allTasks: [TaskItem], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> (id: Int, name: String)? {
        guard let sub = activeBackingSubagentItem(for: task, allTasks: allTasks, subagents: subagents, projects: projects) else { return nil }
        return (sub.taskId > 0 ? sub.taskId : task.id, cleanTitle(sub.name.isEmpty ? sub.prompt : sub.name))
    }

    static func isSubagentBackedWorking(_ task: TaskItem, allTasks: [TaskItem], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> Bool {
        activeBackingSubagentItem(for: task, allTasks: allTasks, subagents: subagents, projects: projects) != nil
    }

    static func waitingBlockerLabel(for task: TaskItem, allTasks: [TaskItem], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> String {
        let sub = backedMap.map { activeBackingSubagent(for: task, backedMap: $0) } ?? activeBackingSubagent(for: task, allTasks: allTasks, subagents: subagents, projects: projects)
        if let sub {
            let nm = sub.name.count > 26 ? "\(sub.name.prefix(25))…" : sub.name
            return nm.isEmpty ? "Subagent working" : "Running: \(nm)"
        }
        guard task.status == "waiting_on" else { return "" }
        let byId = Dictionary(allTasks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        for (idx, did) in task.dependsOn.enumerated() {
            let dep = byId[did]
            if dep?.status == "done" { continue }
            let fallback = idx < task.dependsOnTitles.count ? task.dependsOnTitles[idx] : ""
            let raw = cleanTitle((dep?.title.isEmpty == false ? dep!.title : fallback))
            if !raw.isEmpty {
                let shortT = raw.count > 28 ? "\(raw.prefix(27))…" : raw
                return "Waiting on \(shortT)"
            }
            return "Waiting on prerequisite"
        }
        let prog = task.progress.replacingOccurrences(of: #"^\s*\[(?:blocked|queued|waiting)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive]).trimmingCharacters(in: .whitespacesAndNewlines)
        if prog.lowercased().hasPrefix("waiting on ") {
            var resolved = prog
            if let re = try? NSRegularExpression(pattern: #"(?i)(?:^|(?<=[^A-Za-z0-9_/]))(?:task\s+)?#(\d+)\b"#) {
                let ns = resolved as NSString
                let matches = re.matches(in: resolved, range: NSRange(location: 0, length: ns.length))
                for m in matches.reversed() {
                    let idNum = Int(ns.substring(with: m.range(at: 1))) ?? 0
                    let dt = cleanTitle(byId[idNum]?.title ?? "")
                    resolved = (resolved as NSString).replacingCharacters(in: m.range, with: dt.isEmpty ? "prerequisite" : dt)
                }
            }
            let cleaned = cleanTitle(resolved.replacingOccurrences(of: #"\s*\((?:overlapping|shared resource:)[^)]*\)\s*$"#, with: "", options: [.regularExpression, .caseInsensitive]))
            if !cleaned.isEmpty { return cleaned.count > 36 ? "\(cleaned.prefix(35))…" : cleaned }
        }
        return "Waiting"
    }

    private static func compactMins(_ mins: Int) -> String {
        let m = max(0, mins)
        if m < 60 { return "\(m)m" }
        let h = m / 60, rm = m % 60
        return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
    }

    private static func compactSecs(_ secs: Int64) -> String {
        let s = max(0, secs)
        if s < 60 { return "\(s)s" }
        return compactMins(Int(s / 60))
    }

    static func effectiveStartMs(for t: TaskItem, backingSub: SubagentItem? = nil, detailStartedAt: Int64 = 0, allTasks: [TaskItem] = []) -> Int64 {
        var cands: [Int64] = []
        if t.startedAt > 0 { cands.append(t.startedAt) }
        if detailStartedAt > 0 { cands.append(detailStartedAt) }
        if let sub = backingSub {
            let s0 = sub.startedAt > 0 ? sub.startedAt : sub.at
            if s0 > 0 { cands.append(s0) }
            if sub.taskId > 0, let st = allTasks.first(where: { $0.id == sub.taskId }) {
                let s1 = st.startedAt > 0 ? st.startedAt : st.at
                if s1 > 0 { cands.append(s1) }
            }
        }
        return cands.min() ?? 0
    }

    static func compactDurationSummary(for t: TaskItem, now: Int64, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil, backingSub: SubagentItem? = nil, detailStartedAt: Int64 = 0, detailCompletedAt: Int64 = 0) -> String {
        let est = max(0, t.estimatedMins)
        let resolvedSub = backingSub ?? (backedMap.map { activeBackingSubagentItem(for: t, backedMap: $0) } ?? activeBackingSubagentItem(for: t, allTasks: allTasks, subagents: subagents, projects: projects))
        let isWork = t.status == "working" || resolvedSub != nil
        let done = isTaskDone(t)
        let effStart = effectiveStartMs(for: t, backingSub: resolvedSub, detailStartedAt: detailStartedAt, allTasks: allTasks)
        let fallbackSecs: Int64 = t.activeMins > 0 ? Int64((t.activeMins * 60.0).rounded()) : 0
        let elapsedSecs: Int64 = {
            if done {
                let cAt = max(detailCompletedAt, t.completedAt)
                let end = cAt >= effStart ? cAt : (t.updated >= effStart ? t.updated : 0)
                if effStart > 0 && end >= effStart { return (end - effStart) / 1000 }
                return fallbackSecs
            }
            if isWork {
                if effStart > 0 { return max(0, (now - effStart) / 1000) }
                return fallbackSecs
            }
            return fallbackSecs
        }()
        if isWork {
            return elapsedSecs > 0 ? compactSecs(elapsedSecs) : ""
        }
        if done {
            return elapsedSecs > 0 ? "Took \(compactSecs(elapsedSecs))" : ""
        }
        return est > 0 ? "~\(compactMins(est))" : ""
    }

    static func rowMeta(for t: TaskItem, now: Int64, projectLabel: String = "", allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> CalmRailRowMeta {
        let raw = t.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? t.displayTitle : t.title
        let title = cleanTitle(raw)
        let backed = backedMap ?? activeSubagentTaskMap(allTasks: allTasks.isEmpty ? [t] : allTasks, subagents: subagents, projects: projects)
        let dur = compactDurationSummary(for: t, now: now, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed)
        if t.status == "needs" {
            if t.needsKind == "parent" || t.needsKind == "harness" {
                return .init(title: title, rightText: t.needsStatusLabel, isException: false, isAlert: false, durationText: dur)
            }
            return .init(title: title, rightText: t.effectiveNeedsIsError ? "Needs attention" : "Waiting", isException: true, isAlert: t.effectiveNeedsIsError, durationText: dur)
        }
        if t.subagentOwnerWaitingCount > 0 {
            let n = t.subagentOwnerWaitingCount
            return .init(title: title, rightText: n == 1 ? "1 subagent waiting" : "\(n) subagents waiting", isException: true, isAlert: false, durationText: dur)
        }
        if t.status == "working" {
            return .init(title: title, rightText: projectLabel, isException: false, isAlert: false, durationText: dur)
        }
        if isSubagentBackedWorking(t, backedMap: backed) {
            return .init(title: title, rightText: waitingBlockerLabel(for: t, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed), isException: false, isAlert: false, durationText: dur)
        }
        if t.status == "waiting_on" {
            return .init(title: title, rightText: waitingBlockerLabel(for: t, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed), isException: false, isAlert: false, durationText: dur)
        }
        if t.status == "open" || t.status == "queued" {
            return .init(title: title, rightText: "Queued", isException: false, isAlert: false, durationText: dur)
        }
        if t.status == "idle" && !isTaskDone(t) {
            return .init(title: title, rightText: "Paused", isException: false, isAlert: false, durationText: dur)
        }
        let ago = t.updated > 0 ? IdeStore.ago(now, t.updated) : ""
        return .init(title: title, rightText: ago.isEmpty ? t.statusLabel : ago, isException: false, isAlert: false, durationText: dur)
    }

    static func projectDisplayLabel(slug: String, project: ProjectItem?) -> String {
        if !isNamedProject(slug) { return "General" }
        if let p = project {
            let rawPath = !p.path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? p.path : p.vmPath
            let trimmedPath = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedPath.isEmpty,
               let base = trimmedPath.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init), !base.isEmpty {
                return base
            }
            let t = p.title.trimmingCharacters(in: .whitespacesAndNewlines)
            if !t.isEmpty && !t.contains("/") && !t.contains("\\") { return t }
            if !t.isEmpty {
                let leaf = t.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? t
                if !leaf.isEmpty { return leaf }
            }
            return p.slug
        }
        if slug.contains("/") || slug.contains("\\"),
           let leaf = slug.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init), !leaf.isEmpty {
            return leaf
        }
        return slug.replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ").capitalized
    }

    static func projectLabel(for slug: String, lookup: ProjectLookup) -> String {
        let c = canonicalProjectSlug(slug, lookup: lookup)
        if c.isEmpty { return "General" }
        if let hit = lookup.byLowSlug[c.lowercased()] {
            return projectDisplayLabel(slug: c, project: hit)
        }
        let trimmed = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.contains("/") || trimmed.contains("\\") { return c }
        return projectDisplayLabel(slug: c, project: nil)
    }

    static func projectLabel(for slug: String, projects: [ProjectItem]) -> String {
        projectLabel(for: slug, lookup: projectLookup(for: projects))
    }

    static func buildProjects(tasks: [TaskItem], projects: [ProjectItem], vmConnected: Bool = false, subagents: [SubagentItem] = []) -> [CalmRailProjectSummary] {
        let pl = projectLookup(for: projects)
        let projBySlug = pl.byLowSlug
        func resolveSlug(_ raw: String) -> String { canonicalProjectSlug(raw, lookup: pl) }

        var grouped: [String: [TaskItem]] = [:]
        var canonByLow: [String: String] = [:]
        var activeChildSubsBySlug: [String: Int] = [:]
        var hiddenSiblingDoneBySlug: [String: Int] = [:]
        var hiddenSiblingUnreadBySlug: [String: Int] = [:]
        var taskById: [Int: TaskItem] = [:]
        taskById.reserveCapacity(tasks.count)
        let keyFor: (String) -> String = { slug in
            let low = slug.lowercased()
            if let existing = canonByLow[low] { return existing }
            canonByLow[low] = slug
            return slug
        }
        for p in pl.list where !p.slug.isEmpty && p.status.lowercased() != "archived" {
            let canon = resolveSlug(p.slug)
            if !canon.isEmpty { _ = keyFor(canon) }
        }
        for t in tasks {
            if taskById[t.id] == nil { taskById[t.id] = t }
            if t.status == "working" && t.isSubagentTask {
                activeChildSubsBySlug[keyFor(resolveSlug(t.project)), default: 0] += 1
            }
            guard t.status != "dropped", !t.isSubagentTask, (!t.isBackgroundService || t.status == "needs") else { continue }
            let canon = keyFor(resolveSlug(t.project))
            if !t.isOwnerTask && !isHealthyExternalProjectTask(t) && isNamedProject(canon),
               let proj = projBySlug[canon.lowercased()] {
                let isHiddenSibling = (proj.leadAgentId > 0 && t.agentId > 0 && t.agentId != proj.leadAgentId)
                    || (proj.leadAgentId <= 0 && proj.leadTaskId > 0 && t.agentId <= 0 && t.id != proj.leadTaskId)
                if isHiddenSibling {
                    if t.status == "done" {
                        hiddenSiblingDoneBySlug[canon, default: 0] += 1
                        if IdeStore.isPanelTaskUnread(t) { hiddenSiblingUnreadBySlug[canon, default: 0] += 1 }
                    }
                    continue
                }
            }
            grouped[canon, default: []].append(t)
        }
        var workingSubsBySlug: [String: [SubagentItem]] = [:], globalWorkingSubs: [SubagentItem] = []
        for sub in subagents where sub.isWorking {
            if sub.taskId <= 0 { globalWorkingSubs.append(sub) }
            else if let st = taskById[sub.taskId] { workingSubsBySlug[keyFor(resolveSlug(st.project)), default: []].append(sub) }
        }
        let globalBacked = activeSubagentTaskMap(allTasks: tasks, subagents: subagents, projects: projects, lookup: pl)

        var slugs = Set(grouped.keys)
        for p in pl.list where !p.slug.isEmpty && p.status.lowercased() != "archived" {
            let canon = keyFor(resolveSlug(p.slug))
            if !canon.isEmpty { slugs.insert(canon) }
        }
        return slugs.compactMap { slug in
            let list = (grouped[slug] ?? []).sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
            if list.isEmpty && slug.isEmpty { return nil }
            let projItem = projBySlug[slug.lowercased()]
            if projItem?.status.lowercased() == "archived" { return nil }
            let agentOnly = list.filter { !$0.isOwnerTask }
            let localW = agentOnly.filter { $0.status == "needs" && !$0.isPausedNonOwner }.count + agentOnly.filter { !($0.status == "needs" && !$0.isPausedNonOwner) && $0.subagentOwnerWaitingCount > 0 }.count + max(0, max(0, projItem?.subagentOwnerWaitingCount ?? 0) - agentOnly.reduce(0) { $0 + max(0, $1.subagentOwnerWaitingCount) })
            let w = projItem?.serverWaitingCount.map { max(0, $0) } ?? localW
            let projSubs = (workingSubsBySlug[slug] ?? []) + globalWorkingSubs
            let projBacked = projSubs.isEmpty ? globalBacked : activeSubagentTaskMap(allTasks: tasks, subagents: projSubs, projects: projects, lookup: pl)
            let visibleAgent = filterVisibleSessionTasks(agentOnly, allTasks: tasks, subagents: projSubs, projects: projects, backedMap: projBacked)
            let visibleActive = inProgressTaskIds(from: visibleAgent, allTasks: tasks, subagents: projSubs, projects: projects, backedMap: projBacked).count
            let activeChildSubs = activeChildSubsBySlug[slug] ?? 0
            let a = max(visibleActive, activeChildSubs)
            let leadAid = projItem?.leadAgentId ?? 0
            let groupsByKey = Dictionary(grouping: agentOnly, by: \.groupKey)
            let chosenGroup: [TaskItem] = {
                guard !groupsByKey.isEmpty else { return [] }
                @MainActor func groupRank(_ k: String, _ g: [TaskItem]) -> (Int, Int, Int, Int64, Int64, String) {
                    let wk = g.filter { $0.status == "working" }.count
                    let wt = g.filter { $0.countsAsWaiting }.count
                    let active = wk > 0 || wt > 0
                    let localExt = g.contains { isLocalExternalProjectTask($0) }
                    let stored = leadAid > 0 && g.contains { $0.agentId == leadAid }
                    let tier = (active && localExt) ? 0 : (active && stored) ? 1 : stored ? 2 : active ? 3 : localExt ? 4 : 5
                    let latest = g.reduce(Int64(0)) { max($0, $1.updated) }
                    let lastOut = g.reduce(Int64(0)) { max($0, $1.effectiveOutcomeAt) }
                    return (tier, -wk, -wt, -latest, -lastOut, k)
                }
                let best = groupsByKey.min { groupRank($0.key, $0.value) < groupRank($1.key, $1.value) }?.value ?? []
                return IdeStore.sortPanelTasks(best)
            }()
            let repPool: [TaskItem] = {
                guard !chosenGroup.isEmpty else { return IdeStore.sortPanelTasks(agentOnly) }
                var seen = Set(chosenGroup.map(\.id))
                var merged = chosenGroup
                for t in agentOnly where isHealthyExternalProjectTask(t) && seen.insert(t.id).inserted {
                    merged.append(t)
                }
                return IdeStore.sortPanelTasks(merged)
            }()
            let focusTask = chosenGroup.first { $0.countsAsWaiting }
                ?? chosenGroup.first { $0.status == "working" }
                ?? chosenGroup.first
                ?? repPool.first { $0.countsAsWaiting }
                ?? repPool.first { $0.status == "working" }
                ?? repPool.first
                ?? list.first
            let displayedIds = Set(repPool.map(\.id))
            let extraHidden = agentOnly.filter { !displayedIds.contains($0.id) }
            let d = repPool.filter { $0.status == "done" }.count
            let ud = repPool.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let hiddenDone = (hiddenSiblingDoneBySlug[slug] ?? 0) + extraHidden.filter { $0.status == "done" }.count
            let hiddenUnread = (hiddenSiblingUnreadBySlug[slug] ?? 0) + extraHidden.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let resolvedDone = max(d, max(0, (projItem?.doneCount ?? 0) - hiddenDone))
            let resolvedUnread = alignedProjectUnreadDoneCount(
                visibleDone: d,
                visibleUnread: ud,
                hiddenSiblingDone: hiddenDone,
                hiddenSiblingUnread: hiddenUnread,
                serverDoneCount: projItem?.doneCount ?? 0,
                serverUnreadDoneCount: projItem?.unreadDoneCount ?? 0
            )
            let isCloud = rowIsCloud(project: projItem, focusTask: focusTask, tasks: repPool, vmConnected: vmConnected)
            let label = projectDisplayLabel(slug: slug, project: projItem)
            let projPath: String = {
                let local = (projItem?.path ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                return !local.isEmpty ? local : (projItem?.vmPath ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            }()
            let lastOutcomeAt = agentOnly.reduce(projItem?.lastOutcomeAt ?? 0) { max($0, $1.effectiveOutcomeAt) }
            let createdAt = agentOnly.compactMap { $0.at > 0 ? $0.at : nil }.min() ?? (projItem?.createdAt ?? 0)
            return CalmRailProjectSummary(
                slug: slug,
                label: label,
                path: projPath,
                totalCount: agentOnly.count,
                waitingCount: w,
                activeCount: a,
                doneCount: resolvedDone,
                unreadDoneCount: resolvedUnread,
                latestUpdated: list.first?.updated ?? 0,
                focusTaskId: focusTask?.id,
                focusTask: focusTask,
                isCloud: isCloud,
                lastOutcomeAt: lastOutcomeAt,
                createdAt: createdAt
            )
        }.sorted {
            (-$0.lastOutcomeAt, -$0.createdAt, $0.label.lowercased())
                < (-$1.lastOutcomeAt, -$1.createdAt, $1.label.lowercased())
        }
    }

    static func projectHasFolder(_ slug: String, lookup: ProjectLookup) -> Bool {
        let canon = canonicalProjectSlug(slug, lookup: lookup)
        return isNamedProject(canon) && lookup.folderLowSlugs.contains(canon.lowercased())
    }

    static func projectHasFolder(_ slug: String, projects: [ProjectItem]) -> Bool {
        projectHasFolder(slug, lookup: projectLookup(for: projects))
    }

    static func buildFolderProjects(tasks: [TaskItem], projects: [ProjectItem], vmConnected: Bool = false, subagents: [SubagentItem] = []) -> [CalmRailProjectSummary] {
        let pl = projectLookup(for: projects)
        return buildProjects(tasks: tasks, projects: projects, vmConnected: vmConnected, subagents: subagents).filter { projectHasFolder($0.slug, lookup: pl) }
    }

    /// Canonical Home waiting badge: exact sum of visible sidebar Projects (+ standalone Sessions) waiting counts.
    static func homeWaitingBadgeCount(folderProjects: [CalmRailProjectSummary], standaloneSessions: [CalmRailAgentSession]) -> Int {
        folderProjects.reduce(0) { $0 + max(0, $1.waitingCount) } + standaloneSessions.reduce(0) { $0 + max(0, $1.waitingCount) }
    }

    static func buildStandaloneSessions(tasks: [TaskItem], projects: [ProjectItem], subagents: [SubagentItem] = []) -> [CalmRailAgentSession] {
        let pl = projectLookup(for: projects)
        let standaloneRows = tasks.filter { t in
            guard t.status != "dropped", !t.isOwnerTask, !t.isSubagentTask else { return false }
            guard !t.isBackgroundService || t.status == "needs" else { return false }
            let canon = canonicalProjectSlug(t.project, lookup: pl)
            return !projectHasFolder(canon, lookup: pl)
        }
        let backed = activeSubagentTaskMap(allTasks: tasks, subagents: subagents, projects: projects, lookup: pl)
        return buildProjectAgents(standaloneRows, projects: projects, allTasks: tasks, subagents: subagents, lookup: pl, backedMap: backed).agents
    }

    static func rowIsCloud(project: ProjectItem?, focusTask: TaskItem?, tasks: [TaskItem] = [], vmConnected: Bool) -> Bool {
        sessionRuntimeStatus(for: focusTask, tasks: tasks, project: project, vmConnected: vmConnected).isCloud
    }

    static let taskFilterStorageKey = "hive.taskFilterByScope"
    static let validTaskFilterIds: Set<String> = ["prompts", "not_started", "in_progress", "done"]

    static func isSessionRootAnchor(_ t: TaskItem) -> Bool {
        t.mode != "checklist" && (t.isSessionRoot || t.mode == "direct" || t.mode == "worker")
    }

    static func filterVisibleSessionTasks(_ tasks: [TaskItem], allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> [TaskItem] {
        guard tasks.contains(where: { $0.mode == "checklist" }) else { return tasks }
        let pool = allTasks.isEmpty ? tasks : allTasks
        let backed = backedMap ?? activeSubagentTaskMap(allTasks: pool, subagents: subagents, projects: projects)
        let hasActiveChecklist = tasks.contains {
            $0.mode == "checklist" && ($0.status == "working" || $0.status == "needs" || isSubagentBackedWorking($0, backedMap: backed))
        }
        return tasks.filter { t in
            !isSessionRootAnchor(t) || (!hasActiveChecklist && (t.status == "working" || t.status == "needs"))
        }
    }

    static func isTaskDone(_ t: TaskItem) -> Bool {
        t.status == "done" || (t.status == "idle" && t.completedAt > 0 && !t.outcome.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    static func isTaskUnreadDone(_ t: TaskItem) -> Bool {
        isTaskDone(t) && (t.status == "done" ? IdeStore.isPanelTaskUnread(t) : !(t.reviewedAt > 0 && t.reviewedAt >= t.updated))
    }

    static func taskGlyph(for t: TaskItem, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil, inProgIds: Set<Int>? = nil) -> TaskStatusGlyph {
        let inProg = inProgIds?.contains(t.id) ?? isTaskInProgress(t, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backedMap)
        if inProg { return .running }
        if t.status == "needs" { return t.effectiveNeedsIsError ? .error : .waiting }
        if isTaskDone(t) { return isTaskUnreadDone(t) ? .unreadDone : .readDone }
        return t.status == "waiting_on" ? .dependency : .idle
    }

    static func inProgressTaskIds(from visible: [TaskItem], allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> Set<Int> {
        let pool = allTasks.isEmpty ? visible : allTasks, backed = backedMap ?? activeSubagentTaskMap(allTasks: pool, subagents: subagents, projects: projects)
        let raw = visible.filter { $0.status == "working" || backed[$0.id] != nil }, activeSubCount = subagents.filter(\.isWorking).count
        guard activeSubCount > 0, raw.count > activeSubCount else { return Set(raw.map(\.id)) }
        return Set(raw.sorted { a, b in (backed[a.id] != nil ? 0 : 1, -a.updated, -a.id) < (backed[b.id] != nil ? 0 : 1, -b.updated, -b.id) }.prefix(activeSubCount).map(\.id))
    }

    static func isTaskInProgress(_ t: TaskItem, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> Bool {
        let pool = allTasks.isEmpty ? [t] : allTasks
        let backed = backedMap ?? activeSubagentTaskMap(allTasks: pool, subagents: subagents, projects: projects)
        guard t.status == "working" || isSubagentBackedWorking(t, backedMap: backed) else { return false }
        let activeSubCount = subagents.filter(\.isWorking).count
        guard activeSubCount > 0, !allTasks.isEmpty else { return true }
        let sessTasks = filterVisibleSessionTasks(allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == t.groupKey }, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed)
        return sessTasks.contains(where: { $0.id == t.id }) ? inProgressTaskIds(from: sessTasks, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed).contains(t.id) : true
    }

    static func isTaskNotStarted(_ t: TaskItem, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = [], backedMap: [Int: SubagentItem]? = nil) -> Bool {
        t.status != "dropped" && !isTaskDone(t) && !isTaskInProgress(t, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backedMap)
    }

    static func matchesTaskFilter(_ t: TaskItem, filter: String, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> Bool {
        switch effectiveTaskFilter(current: filter, tabs: []) {
        case "not_started": return isTaskNotStarted(t, allTasks: allTasks, subagents: subagents, projects: projects)
        case "in_progress": return isTaskInProgress(t, allTasks: allTasks, subagents: subagents, projects: projects)
        default: return isTaskDone(t)
        }
    }

    static func sortDoneTasks(_ tasks: [TaskItem]) -> [TaskItem] {
        tasks.sorted { a, b in
            let au = isTaskUnreadDone(a) ? 0 : 1, bu = isTaskUnreadDone(b) ? 0 : 1
            if au != bu { return au < bu }
            if a.updated != b.updated { return a.updated > b.updated }
            return a.id > b.id
        }
    }

    private static func threadStatusRank(_ t: TaskItem, allTasks: [TaskItem], subagents: [SubagentItem], projects: [ProjectItem], backedMap: [Int: SubagentItem], inProgIds: Set<Int>?) -> Int {
        if t.status == "needs" { return t.effectiveNeedsIsError ? 0 : 1 }
        if inProgIds?.contains(t.id) ?? isTaskInProgress(t, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backedMap) { return 2 }
        if isTaskUnreadDone(t) { return 3 }
        if !isTaskDone(t) { return 4 }
        return 5
    }

    static func groupFollowUpThreads(
        _ tasks: [TaskItem],
        allTasks: [TaskItem] = [],
        subagents: [SubagentItem] = [],
        projects: [ProjectItem] = [],
        expandedSet: Set<Int> = [],
        collapsedSet: Set<Int> = [],
        defaultExpandAll: Bool = false,
        backedMap: [Int: SubagentItem]? = nil,
        inProgIds: Set<Int>? = nil
    ) -> [FollowUpThreadGroup] {
        guard !tasks.isEmpty else { return [] }
        let ctxAll = allTasks.isEmpty ? tasks : allTasks
        let backed = backedMap ?? activeSubagentTaskMap(allTasks: ctxAll, subagents: subagents, projects: projects)
        let byId = Dictionary(tasks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        // Strict direct 1-hop grouping: attach `t` to visible root `r` only when `t.followsUpId == r.id`,
        // `r` is present in `tasks`, and `r` is not itself attached as a child.
        var attachedParent: [Int: Int] = [:], hasChildren: Set<Int> = []
        for t in tasks.sorted(by: { $0.id < $1.id }) {
            let pid = t.followsUpId
            if pid > 0, pid != t.id, byId[pid] != nil, attachedParent[pid] == nil, !hasChildren.contains(t.id) {
                attachedParent[t.id] = pid
                hasChildren.insert(pid)
            }
        }
        var order: [Int] = []
        var groups: [Int: [TaskItem]] = [:]
        for t in tasks {
            let rk = attachedParent[t.id] ?? t.id
            if groups[rk] == nil { order.append(rk) }
            groups[rk, default: []].append(t)
        }
        return order.compactMap { rk in
            guard let raw = groups[rk], !raw.isEmpty else { return nil }
            if raw.count == 1 {
                let only = raw[0]
                return FollowUpThreadGroup(rootKey: only.id, parent: only, children: [], rolledGlyph: taskGlyph(for: only, allTasks: ctxAll, subagents: subagents, projects: projects, backedMap: backed, inProgIds: inProgIds), defaultExpanded: false, expanded: false)
            }
            let asc = raw.sorted { $0.id < $1.id }
            let parent = byId[rk] ?? asc[0]
            let children = asc.filter { $0.id != parent.id }
            var bestTask = parent
            var bestRank = threadStatusRank(parent, allTasks: ctxAll, subagents: subagents, projects: projects, backedMap: backed, inProgIds: inProgIds)
            for c in children {
                let r = threadStatusRank(c, allTasks: ctxAll, subagents: subagents, projects: projects, backedMap: backed, inProgIds: inProgIds)
                if r < bestRank { bestRank = r; bestTask = c }
            }
            let defExp = defaultExpandAll || children.contains { $0.status == "needs" || (inProgIds?.contains($0.id) ?? isTaskInProgress($0, allTasks: ctxAll, subagents: subagents, projects: projects, backedMap: backed)) || isTaskUnreadDone($0) }
            let isExp = expandedSet.contains(rk) ? true : (collapsedSet.contains(rk) ? false : defExp)
            return FollowUpThreadGroup(
                rootKey: rk,
                parent: parent,
                children: children,
                rolledGlyph: taskGlyph(for: bestTask, allTasks: ctxAll, subagents: subagents, projects: projects, backedMap: backed, inProgIds: inProgIds),
                defaultExpanded: defExp,
                expanded: isExp
            )
        }
    }

    static func taskFilterTabs(notStarted: Int, inProgress: Int, unread: Int = 0, done: Int, includePrompts: Bool = true) -> [(id: String, label: String)] {
        let counts: [(id: String, label: String)] = [
            ("not_started", "Not started \(notStarted)"),
            ("in_progress", "In progress \(inProgress)"),
            ("done", unread > 0 ? "Done \(unread)" : "Done"),
        ]
        if includePrompts { return [("prompts", "Prompts")] + counts }
        guard notStarted + inProgress + done > 0 else { return [] }
        return counts
    }

    static func topPrefetchTaskIds(from list: [TaskItem], limit: Int = 8) -> [Int] {
        list.filter { $0.status != "dropped" && !$0.isOwnerTask && !$0.outcomeComplete }.sorted {
            let ua = IdeStore.isPanelTaskUnread($0), ub = IdeStore.isPanelTaskUnread($1)
            return ua != ub ? ua : ($0.updated != $1.updated ? $0.updated > $1.updated : $0.id > $1.id)
        }.prefix(max(1, limit)).map(\.id)
    }

    static func adjacentPrefetchTaskIds(around id: Int, allTasks: [TaskItem], projects: [ProjectItem], loadedTask: TaskItem? = nil) -> [Int] {
        guard id > 0 else { return [] }
        var seen: Set<Int> = [id], out: [Int] = []
        let pushAdj: ([TaskItem]) -> Void = { list in
            guard let i = list.firstIndex(where: { $0.id == id }) else { return }
            for d in [-1, 1, 2] where list.indices.contains(i + d) && list[i + d].id > 0 && !list[i + d].outcomeComplete && seen.insert(list[i + d].id).inserted { out.append(list[i + d].id) }
        }
        let pl = projectLookup(for: projects)
        let cur = allTasks.first(where: { $0.id == id }) ?? (loadedTask?.id == id ? loadedTask : nil), curSlug = cur.map { canonicalProjectSlug($0.project, lookup: pl) } ?? "", curGroup = cur?.groupKey ?? ""
        let scopedUnread = allTasks.filter {
            $0.status != "dropped" && !$0.isOwnerTask && !$0.isSubagentTask && !isSecondaryProjectSubagent($0, lookup: pl)
                && (!$0.isBackgroundService || $0.status == "needs") && (IdeStore.isPanelTaskUnread($0) || isTaskUnreadDone($0))
                && (isNamedProject(curSlug)
                    ? canonicalProjectSlug($0.project, lookup: pl).caseInsensitiveCompare(curSlug) == .orderedSame
                    : (!curGroup.isEmpty && !isNamedProject(canonicalProjectSlug($0.project, lookup: pl)) && $0.groupKey == curGroup))
        }
        let byRec: (TaskItem, TaskItem) -> Bool = { ($0.updated, $0.id) > ($1.updated, $1.id) }
        pushAdj(scopedUnread.sorted(by: byRec))
        if let cur { pushAdj(IdeStore.sortPanelTasks(allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && $0.groupKey == cur.groupKey })) }
        return out
    }

    static func effectiveTaskFilter(current: String, tabs: [(id: String, label: String)]) -> String {
        if !tabs.isEmpty {
            if tabs.contains(where: { $0.id == current }) { return current }
            return tabs.contains(where: { $0.id == "prompts" }) ? "prompts" : "done"
        }
        return validTaskFilterIds.contains(current) ? current : "done"
    }

    static func taskFilterEmptyMessage(for filter: String) -> String {
        switch effectiveTaskFilter(current: filter, tabs: []) {
        case "prompts": return "No prompts recorded yet."
        case "not_started": return "No dependent tasks waiting to start."
        case "in_progress": return "No tasks in progress."
        default: return "No completed tasks yet."
        }
    }

    static func savedTaskFilter(for scopeKey: String, defaultFilter: String = "prompts", defaults: UserDefaults = .standard) -> String {
        let fallback = validTaskFilterIds.contains(defaultFilter) ? defaultFilter : "prompts"
        guard !scopeKey.isEmpty,
              let dict = defaults.dictionary(forKey: taskFilterStorageKey) as? [String: String],
              let saved = dict[scopeKey] else { return fallback }
        if saved == "unread" { return "done" }
        return validTaskFilterIds.contains(saved) ? saved : fallback
    }

    static func saveTaskFilter(_ filter: String, for scopeKey: String, defaults: UserDefaults = .standard) {
        let norm = effectiveTaskFilter(current: filter, tabs: [])
        guard !scopeKey.isEmpty, validTaskFilterIds.contains(norm) else { return }
        var dict = (defaults.dictionary(forKey: taskFilterStorageKey) as? [String: String]) ?? [:]
        dict[scopeKey] = norm
        defaults.set(dict, forKey: taskFilterStorageKey)
    }

    static func sidebarCountMeta(
        waiting: Int,
        unreadDone: Int,
        done: Int,
        active: Int,
        hasError: Bool = false,
        fallback: String = ""
    ) -> (text: String, dot: Color, isAccent: Bool, isGood: Bool) {
        if waiting > 0 {
            return ("\(waiting) waiting", hasError ? Ink.alert : Ink.honey, true, false)
        }
        if unreadDone > 0 {
            return ("\(unreadDone)", Ink.good, false, true)
        }
        return ("", active > 0 ? Ink.muted : Ink.strong, false, false)
    }
}

@MainActor final class IdeDerivedCache {
    var localRev: Int = 0
    var allTasksSrc: [TaskItem] = [], allTasksLocalRev: Int = -1, allTasksVal: [TaskItem] = []
    var subsRemoteSrc: [SubagentItem] = [], subsTasksSrc: [TaskItem] = [], subsLocalRev: Int = -1, subsSelectedChat: Int? = nil, subsLoadedTaskId: Int? = nil, subsVal: [SubagentItem] = []
    var modelInitialized = false, modelVmConnected = false
    var modelTasksSrc: [TaskItem] = [], modelProjectsSrc: [ProjectItem] = [], modelSubsSrc: [SubagentItem] = []
    var projectsList: [CalmRailProjectSummary] = [], folderProjectsList: [CalmRailProjectSummary] = []
    var standaloneSessionsList: [CalmRailAgentSession] = [], activeSubagentMap: [Int: SubagentItem] = [:]
    var waitTasksSrc: [TaskItem] = [], waitProjectsSrc: [ProjectItem] = [], waitCountInit = false, waitCountVal = 0
    var olderDoneNextBeforeId: [String: Int] = [:]
}

extension IdeStore {
    var cachedAllTasks: [TaskItem] {
        if localSessions.isEmpty { return tasks }
        let c = derivedCache
        if c.allTasksLocalRev == c.localRev, CalmRailModel.sameArrayStorage(tasks, c.allTasksSrc) { return c.allTasksVal }
        let merged = tasks + localSessions.values.map(\.task)
        c.allTasksSrc = tasks; c.allTasksLocalRev = c.localRev; c.allTasksVal = merged
        return merged
    }

    func computeCachedSubagents(remote: [SubagentItem]) -> [SubagentItem] {
        let c = derivedCache, curLoadedId = loadedTask?.id
        if c.subsLocalRev == c.localRev, c.subsSelectedChat == selectedChat, c.subsLoadedTaskId == curLoadedId,
           CalmRailModel.sameArrayStorage(remote, c.subsRemoteSrc), CalmRailModel.sameArrayStorage(tasks, c.subsTasksSrc) {
            return c.subsVal
        }
        let next: [SubagentItem]
        if let task {
            let known = Set(remote.map(\.taskId))
            next = SubagentItem.sorted(remote.map(Self.sanitizedSubagent) + children(of: task).filter { !known.contains($0.id) }.map {
                let hasContext = !$0.why.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !$0.need.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || $0.hasPendingApproval
                let isEmptyPaused = $0.status == "needs" && !hasContext && !$0.effectiveNeedsIsError
                return SubagentItem(["id": "task:\($0.id)", "kind": "child_task", "task_id": $0.id, "name": $0.title,
                                     "status": $0.status, "prompt": $0.quote, "summary": $0.homeDetail, "updated": $0.updated, "model": $0.agentModel,
                                     "needs_kind": (isEmptyPaused && $0.needsKind.isEmpty) ? "paused" : $0.needsKind,
                                     "needs_is_error": $0.effectiveNeedsIsError, "why": $0.why, "need": $0.need,
                                     "human_required": ($0.isOwnerWaitingTask && !isEmptyPaused)])
            })
        } else {
            next = SubagentItem.sorted(remote.map(Self.sanitizedSubagent))
        }
        c.subsRemoteSrc = remote; c.subsTasksSrc = tasks; c.subsLocalRev = c.localRev
        c.subsSelectedChat = selectedChat; c.subsLoadedTaskId = curLoadedId
        if next != c.subsVal { c.subsVal = next }
        return c.subsVal
    }

    private func ensureDerivedRailModel() {
        let curTasks = allTasks, curProjects = projects, curSubs = subagents, curVm = vmConnected, c = derivedCache
        if c.modelInitialized, c.modelVmConnected == curVm,
           CalmRailModel.sameArrayStorage(curTasks, c.modelTasksSrc),
           CalmRailModel.sameArrayStorage(curProjects, c.modelProjectsSrc),
           CalmRailModel.sameArrayStorage(curSubs, c.modelSubsSrc) {
            return
        }
        let pl = CalmRailModel.projectLookup(for: curProjects)
        let builtProjs = CalmRailModel.buildProjects(tasks: curTasks, projects: curProjects, vmConnected: curVm, subagents: curSubs)
        c.projectsList = builtProjs
        c.folderProjectsList = builtProjs.filter { CalmRailModel.projectHasFolder($0.slug, lookup: pl) }
        c.standaloneSessionsList = CalmRailModel.buildStandaloneSessions(tasks: curTasks, projects: curProjects, subagents: curSubs)
        c.activeSubagentMap = CalmRailModel.activeSubagentTaskMap(allTasks: curTasks, subagents: curSubs, projects: curProjects, lookup: pl)
        c.modelTasksSrc = curTasks; c.modelProjectsSrc = curProjects; c.modelSubsSrc = curSubs; c.modelVmConnected = curVm; c.modelInitialized = true
    }

    var cachedProjectsList: [CalmRailProjectSummary] { ensureDerivedRailModel(); return derivedCache.projectsList }
    var cachedFolderProjects: [CalmRailProjectSummary] { ensureDerivedRailModel(); return derivedCache.folderProjectsList }
    var cachedStandaloneSessions: [CalmRailAgentSession] { ensureDerivedRailModel(); return derivedCache.standaloneSessionsList }
    var cachedActiveSubagentMap: [Int: SubagentItem] { ensureDerivedRailModel(); return derivedCache.activeSubagentMap }

    func cachedLeftRailWaitCount(_ compute: () -> Int) -> Int {
        let curTasks = allTasks, curProjects = projects, c = derivedCache
        if c.waitCountInit, CalmRailModel.sameArrayStorage(curTasks, c.waitTasksSrc), CalmRailModel.sameArrayStorage(curProjects, c.waitProjectsSrc) {
            return c.waitCountVal
        }
        let val = compute()
        c.waitTasksSrc = curTasks; c.waitProjectsSrc = curProjects; c.waitCountVal = val; c.waitCountInit = true
        return val
    }

    func olderDoneKey(for slug: String) -> String {
        CalmRailModel.canonicalProjectSlug(slug, projects: projects).lowercased()
    }

    func olderDoneTasks(for slug: String) -> [TaskItem] {
        let k = olderDoneKey(for: slug)
        return k.isEmpty ? [] : (olderDoneTasksByProject[k] ?? [])
    }

    func olderDoneTask(id: Int) -> TaskItem? {
        guard id > 0, !olderDoneTasksByProject.isEmpty else { return nil }
        for list in olderDoneTasksByProject.values {
            if let hit = list.first(where: { $0.id == id }) { return hit }
        }
        return nil
    }

    func updateOlderDoneReadState(taskId: Int, reviewedAt: Int64) {
        guard taskId > 0, !olderDoneTasksByProject.isEmpty else { return }
        for (k, var list) in olderDoneTasksByProject {
            if let idx = list.firstIndex(where: { $0.id == taskId }) {
                list[idx].reviewedAt = reviewedAt
                if reviewedAt > 0 { list[idx].checkedAt = max(list[idx].checkedAt, reviewedAt); list[idx].unreadUpdates = 0 }
                olderDoneTasksByProject[k] = list
                return
            }
        }
    }

    func fetchOlderDoneTasks(projectSlug: String, currentDoneTasks: [TaskItem] = [], limit: Int = 30) {
        let canon = CalmRailModel.canonicalProjectSlug(projectSlug, projects: projects), key = canon.lowercased()
        guard !canon.isEmpty, !loadingOlderDone.contains(key) else { return }
        var before = olderDoneNextBefore[key] ?? 0, beforeId = derivedCache.olderDoneNextBeforeId[key] ?? 0
        for t in currentDoneTasks + (olderDoneTasksByProject[key] ?? []) where t.updated > 0 {
            if before == 0 || t.updated < before || (t.updated == before && (beforeId == 0 || t.id < beforeId)) {
                before = t.updated; beforeId = t.id
            }
        }
        loadingOlderDone.insert(key)
        let enc = Self.encodedProjectSlugPathSegment(canon)
        let curQ = before > 0 ? "&before_updated=\(before)\(beforeId > 0 ? "&before_id=\(beforeId)" : "")" : ""
        let path = "/api/projects/\(enc)/done?limit=\(limit)\(curQ)"
        Task {
            defer { loadingOlderDone.remove(key) }
            guard let data = await apiData("GET", path, timeout: 15, idempotent: true, silent: true) else { return }
            let parsed = await Task.detached(priority: .userInitiated) { () -> (tasks: [TaskItem], hasMore: Bool, nextBefore: Int64, nextBeforeId: Int, totalDone: Int)? in
                guard let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
                let items = IdeStore.parseDashboardState(data: data, prevTok: [:])?.tasks ?? []
                let more = (obj["has_more"] as? Bool) ?? ((obj["has_more"] as? NSNumber)?.intValue ?? 0 != 0)
                let nextCur = (obj["next_before_updated"] as? NSNumber)?.int64Value ?? 0
                let nextId = (obj["next_before_id"] as? NSNumber)?.intValue ?? 0
                let total = (obj["total_done"] as? NSNumber)?.intValue ?? 0
                return (items, more, nextCur, nextId, total)
            }.value
            guard let parsed else { return }
            var merged = olderDoneTasksByProject[key] ?? []
            var idxById = Dictionary(merged.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { a, _ in a })
            for item in parsed.tasks {
                if let i = idxById[item.id] { merged[i] = item }
                else { idxById[item.id] = merged.count; merged.append(item) }
            }
            if olderDoneTasksByProject[key] != merged { olderDoneTasksByProject[key] = merged }
            olderDoneHasMore[key] = parsed.hasMore
            if parsed.nextBefore > 0 { olderDoneNextBefore[key] = parsed.nextBefore }
            if parsed.nextBeforeId > 0 { derivedCache.olderDoneNextBeforeId[key] = parsed.nextBeforeId }
            if parsed.totalDone > 0 { olderDoneTotalByProject[key] = parsed.totalDone }
        }
    }
}
