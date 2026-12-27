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
}

struct CalmRailProjectLead: Equatable {
    let slug: String
    let label: String
    let leadAgent: CalmRailAgentSession?
    let secondarySubagents: [SubagentItem]
    let ownerTasks: [TaskItem]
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

    static func canonicalProjectSlug(_ raw: String, projects: [ProjectItem]) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isNamedProject(trimmed) else { return "" }
        let low = trimmed.lowercased()
        let normPath = trimmed.hasSuffix("/") && trimmed.count > 1 ? String(trimmed.dropLast()) : trimmed
        let normLow = normPath.lowercased()
        let pathMatches: (String) -> Bool = { rawP in
            let pp = rawP.trimmingCharacters(in: .whitespacesAndNewlines)
            let pNorm = pp.hasSuffix("/") && pp.count > 1 ? String(pp.dropLast()) : pp
            return !pNorm.isEmpty && pNorm.lowercased() == normLow
        }
        if let hit = projects.first(where: { p in
            if p.slug.isEmpty { return false }
            if p.slug.lowercased() == low { return true }
            if !p.title.isEmpty && p.title.lowercased() == low { return true }
            return pathMatches(p.path) || pathMatches(p.vmPath)
        }) {
            return hit.slug
        }
        if trimmed.contains("/") || trimmed.contains("\\"),
           let base = normPath.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init), !base.isEmpty {
            let baseLow = base.lowercased()
            if let hit = projects.first(where: { !$0.slug.isEmpty && ($0.slug.lowercased() == baseLow || $0.title.lowercased() == baseLow) }) {
                return hit.slug
            }
            return base
        }
        return trimmed
    }

    /// Only truly running/queued agent work counts as Active (never waiting-for-owner `needs`, `idle`, or `waiting_on`).
    static let activeAgentStatuses: Set<String> = ["working", "open", "queued"]

    static func isNamedProject(_ slug: String) -> Bool {
        let s = slug.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !s.isEmpty && s != "general" && s != "_general" && s != "scratch"
    }

    static func isHealthyExternalProjectTask(_ task: TaskItem) -> Bool {
        task.mode == "external" && !(task.status == "needs" && task.effectiveNeedsIsError)
    }

    static func isSecondaryProjectSubagent(_ task: TaskItem, projects: [ProjectItem]) -> Bool {
        guard !task.isOwnerTask, !isHealthyExternalProjectTask(task) else { return false }
        let canon = canonicalProjectSlug(task.project, projects: projects)
        guard isNamedProject(canon),
              let proj = projects.first(where: { $0.slug.caseInsensitiveCompare(canon) == .orderedSame }) else {
            return false
        }
        if proj.leadAgentId > 0, task.agentId > 0 {
            return task.agentId != proj.leadAgentId
        }
        if proj.leadTaskId > 0, task.agentId <= 0 {
            return task.id != proj.leadTaskId
        }
        return false
    }

    static func buildProjectLead(
        slug: String,
        allTasks: [TaskItem],
        projects: [ProjectItem],
        liveSubagents: [SubagentItem] = []
    ) -> CalmRailProjectLead {
        let canon = canonicalProjectSlug(slug, projects: projects)
        let label = projectLabel(for: canon, projects: projects)
        let rows = allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs")
                && canonicalProjectSlug($0.project, projects: projects) == canon
        }
        let built = buildProjectAgents(rows, projects: projects)
        let ownerTasks = built.ownerTasks
        let agents = built.agents
        guard !agents.isEmpty else {
            return CalmRailProjectLead(slug: canon, label: label, leadAgent: nil, secondarySubagents: SubagentItem.sorted(liveSubagents), ownerTasks: ownerTasks)
        }
        let storedLeadAid = projects.first(where: { $0.slug.caseInsensitiveCompare(canon) == .orderedSame })?.leadAgentId ?? 0
        let chosen: CalmRailAgentSession = {
            if storedLeadAid > 0, let hit = agents.first(where: { ag in ag.tasks.contains { $0.agentId == storedLeadAid } }) {
                return hit
            }
            return agents[0]
        }()
        let leadTitle = isNamedProject(canon) ? label : chosen.title
        var seenLeadIds = Set(chosen.tasks.filter { !$0.isOwnerTask }.map(\.id))
        var mergedLeadTasks = chosen.tasks.filter { !$0.isOwnerTask }
        for ag in agents where ag.id != chosen.id {
            for t in ag.tasks where !t.isOwnerTask && isHealthyExternalProjectTask(t) && seenLeadIds.insert(t.id).inserted {
                mergedLeadTasks.append(t)
            }
        }
        let sortedLeadTasks = IdeStore.sortPanelTasks(mergedLeadTasks)
        let normalizedLead = CalmRailAgentSession(
            id: chosen.id,
            title: leadTitle,
            harness: chosen.harness,
            projectSlug: canon,
            representative: chosen.representative,
            tasks: sortedLeadTasks,
            waitingCount: sortedLeadTasks.filter { $0.countsAsWaiting }.count,
            workingCount: sortedLeadTasks.filter { $0.status == "working" }.count,
            activeCount: sortedLeadTasks.filter { activeAgentStatuses.contains($0.status) }.count,
            doneCount: sortedLeadTasks.filter { $0.status == "done" }.count,
            unreadDoneCount: sortedLeadTasks.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count,
            hasError: sortedLeadTasks.contains { $0.status == "needs" && !$0.isPausedNonOwner && $0.effectiveNeedsIsError },
            hasView: sortedLeadTasks.contains { $0.hasView },
            latestUpdated: sortedLeadTasks.reduce(chosen.latestUpdated) { max($0, $1.updated) },
            lastOutcomeAt: sortedLeadTasks.reduce(chosen.lastOutcomeAt) { max($0, $1.effectiveOutcomeAt) },
            createdAt: sortedLeadTasks.compactMap { $0.at > 0 ? $0.at : nil }.min() ?? chosen.createdAt
        )
        let secondary: [SubagentItem] = agents.filter { ag in
            ag.id != chosen.id && ag.tasks.contains { !isHealthyExternalProjectTask($0) }
        }.map { ag in
            let rep = ag.representative
            let sid = rep.agentId > 0 ? "agent-\(rep.agentId)" : "task-\(rep.id)"
            let st = ag.hasError ? "error" : (ag.workingCount > 0 ? "working" : (ag.waitingCount > 0 ? "needs" : rep.status))
            let summary = rep.outcome.isEmpty ? rep.progress : rep.outcome
            let effNeedsKind = ag.hasError ? (rep.needsKind.isEmpty ? "error" : rep.needsKind) : rep.needsKind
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
                humanRequired: rep.isOwnerWaitingTask
            )
        }
        let mergedSubs = mergeProjectSubagents(live: liveSubagents, secondary: secondary)
        return CalmRailProjectLead(
            slug: canon,
            label: label,
            leadAgent: normalizedLead,
            secondarySubagents: mergedSubs,
            ownerTasks: ownerTasks
        )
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
    var openOwnerTasks: [TaskItem] {
        let rank: (TaskItem) -> Int = { $0.status == "working" ? 0 : ($0.status == "open" ? 1 : ($0.status == "waiting_on" ? 2 : 3)) }
        return tasks.filter { $0.isOwnerTask && !["done", "dropped"].contains($0.status) }.sorted { a, b in
            let (ra, rb) = (rank(a), rank(b)); if ra != rb { return ra < rb }
            let (da, db) = (a.dueAt > 0 ? a.dueAt : Int64.max, b.dueAt > 0 ? b.dueAt : Int64.max); return da != db ? da < db : a.id > b.id
        }
    }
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

extension CalmRailModel {
    static func rowMeta(for t: TaskItem, now: Int64, projectLabel: String = "") -> CalmRailRowMeta {
        let raw = t.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? t.displayTitle : t.title
        let title = cleanTitle(raw)
        if t.status == "needs" {
            if t.needsKind == "parent" || t.needsKind == "harness" {
                return .init(title: title, rightText: t.needsStatusLabel, isException: false, isAlert: false)
            }
            return .init(title: title, rightText: t.effectiveNeedsIsError ? "Needs attention" : "Waiting", isException: true, isAlert: t.effectiveNeedsIsError)
        }
        if t.subagentOwnerWaitingCount > 0 {
            let n = t.subagentOwnerWaitingCount
            return .init(title: title, rightText: n == 1 ? "1 subagent waiting" : "\(n) subagents waiting", isException: true, isAlert: false)
        }
        if t.status == "working" {
            return .init(title: title, rightText: projectLabel.isEmpty ? "Running" : projectLabel, isException: false, isAlert: false)
        }
        if t.status == "waiting_on" {
            return .init(title: title, rightText: "Up next", isException: false, isAlert: false)
        }
        if t.status == "idle" && !isTaskDone(t) {
            return .init(title: title, rightText: "Paused", isException: false, isAlert: false)
        }
        let ago = t.updated > 0 ? IdeStore.ago(now, t.updated) : ""
        return .init(title: title, rightText: ago.isEmpty ? t.statusLabel : ago, isException: false, isAlert: false)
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

    static func projectLabel(for slug: String, projects: [ProjectItem]) -> String {
        let c = canonicalProjectSlug(slug, projects: projects)
        if c.isEmpty { return "General" }
        if let hit = projects.first(where: { $0.slug.caseInsensitiveCompare(c) == .orderedSame }) {
            return projectDisplayLabel(slug: c, project: hit)
        }
        let trimmed = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.contains("/") || trimmed.contains("\\") { return c }
        return projectDisplayLabel(slug: c, project: nil)
    }

    static func buildProjects(tasks: [TaskItem], projects: [ProjectItem], vmConnected: Bool = false) -> [CalmRailProjectSummary] {
        var projBySlug: [String: ProjectItem] = [:]
        var projByTitle: [String: ProjectItem] = [:]
        var projByPath: [String: ProjectItem] = [:]
        for p in projects where !p.slug.isEmpty {
            let lowSlug = p.slug.lowercased()
            if projBySlug[lowSlug] == nil { projBySlug[lowSlug] = p }
            let lowTitle = p.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if !lowTitle.isEmpty, projByTitle[lowTitle] == nil { projByTitle[lowTitle] = p }
            for rawP in [p.path, p.vmPath] {
                let pp = rawP.trimmingCharacters(in: .whitespacesAndNewlines)
                let pNorm = (pp.hasSuffix("/") && pp.count > 1 ? String(pp.dropLast()) : pp).lowercased()
                if !pNorm.isEmpty, projByPath[pNorm] == nil { projByPath[pNorm] = p }
            }
        }
        func resolveSlug(_ raw: String) -> String {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard isNamedProject(trimmed) else { return "" }
            let low = trimmed.lowercased()
            let norm = (trimmed.hasSuffix("/") && trimmed.count > 1 ? String(trimmed.dropLast()) : trimmed).lowercased()
            if let hit = projBySlug[low] ?? projByTitle[low] ?? projByPath[norm] { return hit.slug }
            if trimmed.contains("/") || trimmed.contains("\\"),
               let base = trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init), !base.isEmpty {
                let lowBase = base.lowercased()
                if let hit = projBySlug[lowBase] ?? projByTitle[lowBase] { return hit.slug }
                return base
            }
            return trimmed
        }

        var grouped: [String: [TaskItem]] = [:]
        for t in tasks {
            guard t.status != "dropped", !t.isSubagentTask, (!t.isBackgroundService || t.status == "needs") else { continue }
            let canon = resolveSlug(t.project)
            if !t.isOwnerTask && !isHealthyExternalProjectTask(t) && isNamedProject(canon),
               let proj = projBySlug[canon.lowercased()] {
                if proj.leadAgentId > 0, t.agentId > 0 {
                    if t.agentId != proj.leadAgentId { continue }
                } else if proj.leadTaskId > 0, t.agentId <= 0 {
                    if t.id != proj.leadTaskId { continue }
                }
            }
            grouped[canon, default: []].append(t)
        }

        var slugs = Set(grouped.keys)
        for p in projects where !p.slug.isEmpty && p.status.lowercased() != "archived" {
            let canon = resolveSlug(p.slug)
            if !canon.isEmpty { slugs.insert(canon) }
        }
        return slugs.compactMap { slug in
            let list = (grouped[slug] ?? []).sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
            if list.isEmpty && slug.isEmpty { return nil }
            let projItem = projBySlug[slug.lowercased()]
            if projItem?.status.lowercased() == "archived" { return nil }
            let agentOnly = list.filter { !$0.isOwnerTask }
            let directOwnerWait = agentOnly.filter { $0.status == "needs" && !$0.isPausedNonOwner }.count
            let parentSubWait = agentOnly.filter { !($0.status == "needs" && !$0.isPausedNonOwner) && $0.subagentOwnerWaitingCount > 0 }.count
            let sumTaskSubWait = agentOnly.reduce(0) { $0 + max(0, $1.subagentOwnerWaitingCount) }
            let projSubWait = max(0, projItem?.subagentOwnerWaitingCount ?? 0)
            let w = directOwnerWait + parentSubWait + max(0, projSubWait - sumTaskSubWait)
            let a = agentOnly.filter { activeAgentStatuses.contains($0.status) }.count
            let d = agentOnly.filter { $0.status == "done" }.count
            let ud = agentOnly.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let leadAid = projItem?.leadAgentId ?? 0
            let primaryLead = leadAid > 0 ? IdeStore.sortPanelTasks(agentOnly.filter { $0.agentId == leadAid }) : []
            let focusTask: TaskItem?
            let repPool: [TaskItem]
            if !primaryLead.isEmpty {
                focusTask = primaryLead.first { $0.countsAsWaiting }
                    ?? primaryLead.first { $0.status == "working" }
                    ?? primaryLead.first
                var seen = Set(primaryLead.map(\.id))
                var merged = primaryLead
                for t in agentOnly where isHealthyExternalProjectTask(t) && seen.insert(t.id).inserted {
                    merged.append(t)
                }
                repPool = IdeStore.sortPanelTasks(merged)
            } else {
                let sortedAgents = IdeStore.sortPanelTasks(agentOnly)
                focusTask = sortedAgents.first { $0.countsAsWaiting }
                    ?? sortedAgents.first { $0.status == "working" }
                    ?? sortedAgents.first
                    ?? list.first
                if let ft = focusTask, !ft.isOwnerTask {
                    let chosenGroup = sortedAgents.filter { $0.groupKey == ft.groupKey }
                    var seen = Set(chosenGroup.map(\.id))
                    var merged = chosenGroup
                    for t in sortedAgents where isHealthyExternalProjectTask(t) && seen.insert(t.id).inserted {
                        merged.append(t)
                    }
                    repPool = IdeStore.sortPanelTasks(merged)
                } else {
                    repPool = sortedAgents
                }
            }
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
                doneCount: max(d, projItem?.doneCount ?? 0),
                unreadDoneCount: max(ud, projItem?.unreadDoneCount ?? 0),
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

    static func projectHasFolder(_ slug: String, projects: [ProjectItem]) -> Bool {
        let canon = canonicalProjectSlug(slug, projects: projects)
        guard isNamedProject(canon),
              let p = projects.first(where: { $0.slug.caseInsensitiveCompare(canon) == .orderedSame }) else { return false }
        return p.hasFolder
    }

    static func buildFolderProjects(tasks: [TaskItem], projects: [ProjectItem], vmConnected: Bool = false) -> [CalmRailProjectSummary] {
        let all = buildProjects(tasks: tasks, projects: projects, vmConnected: vmConnected)
        return all.filter { projectHasFolder($0.slug, projects: projects) }
    }

    static func buildStandaloneSessions(tasks: [TaskItem], projects: [ProjectItem]) -> [CalmRailAgentSession] {
        let standaloneRows = tasks.filter { t in
            guard t.status != "dropped", !t.isOwnerTask, !t.isSubagentTask else { return false }
            guard !t.isBackgroundService || t.status == "needs" else { return false }
            let canon = canonicalProjectSlug(t.project, projects: projects)
            return !projectHasFolder(canon, projects: projects)
        }
        return buildProjectAgents(standaloneRows, projects: projects).agents
    }

    static func rowIsCloud(project: ProjectItem?, focusTask: TaskItem?, tasks: [TaskItem] = [], vmConnected: Bool) -> Bool {
        sessionRuntimeStatus(for: focusTask, tasks: tasks, project: project, vmConnected: vmConnected).isCloud
    }

    static let taskFilterStorageKey = "hive.taskFilterByScope"
    static let validTaskFilterIds: Set<String> = ["not_started", "in_progress", "unread", "done"]

    static func isSessionRootAnchor(_ t: TaskItem) -> Bool {
        t.mode != "checklist" && (t.isSessionRoot || t.mode == "direct" || t.mode == "worker")
    }

    static func filterVisibleSessionTasks(_ tasks: [TaskItem]) -> [TaskItem] {
        guard tasks.contains(where: { $0.mode == "checklist" }) else { return tasks }
        let hasActiveChecklist = tasks.contains { $0.mode == "checklist" && ($0.status == "working" || $0.status == "needs") }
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

    static func taskGlyph(for t: TaskItem) -> TaskStatusGlyph {
        if t.status == "working" { return .running }
        if t.status == "needs" { return t.effectiveNeedsIsError ? .error : .waiting }
        if isTaskDone(t) { return isTaskUnreadDone(t) ? .unreadDone : .readDone }
        return t.status == "waiting_on" ? .dependency : .idle
    }

    static func isTaskNotStarted(_ t: TaskItem) -> Bool {
        guard t.status != "dropped", !isTaskDone(t) else { return false }
        return t.status == "waiting_on" || ((t.status == "open" || t.status == "queued") && !t.dependsOn.isEmpty)
    }

    static func isTaskInProgress(_ t: TaskItem) -> Bool {
        t.status != "dropped" && !isTaskDone(t) && !isTaskNotStarted(t)
    }

    static func matchesTaskFilter(_ t: TaskItem, filter: String) -> Bool {
        switch filter {
        case "not_started": return isTaskNotStarted(t)
        case "in_progress": return isTaskInProgress(t)
        case "unread": return isTaskUnreadDone(t)
        case "done": return isTaskDone(t)
        default: return isTaskUnreadDone(t)
        }
    }

    static func taskFilterTabs(notStarted: Int, inProgress: Int, unread: Int, done: Int) -> [(id: String, label: String)] {
        guard notStarted + inProgress + done > 0 else { return [] }
        return [
            ("not_started", "Not started (\(notStarted))"),
            ("in_progress", "In progress (\(inProgress))"),
            ("unread", "Unread (\(unread))"),
            ("done", "Done (\(done))"),
        ]
    }

    static func effectiveTaskFilter(current: String, tabs: [(id: String, label: String)]) -> String {
        validTaskFilterIds.contains(current) ? current : "unread"
    }

    static func taskFilterEmptyMessage(for filter: String) -> String {
        switch filter {
        case "not_started": return "No dependent tasks waiting to start."
        case "in_progress": return "No tasks in progress."
        case "done": return "No completed tasks yet."
        default: return "No unread tasks."
        }
    }

    static func savedTaskFilter(for scopeKey: String, defaults: UserDefaults = .standard) -> String {
        guard !scopeKey.isEmpty,
              let dict = defaults.dictionary(forKey: taskFilterStorageKey) as? [String: String],
              let saved = dict[scopeKey],
              validTaskFilterIds.contains(saved) else { return "unread" }
        return saved
    }

    static func saveTaskFilter(_ filter: String, for scopeKey: String, defaults: UserDefaults = .standard) {
        guard !scopeKey.isEmpty, validTaskFilterIds.contains(filter) else { return }
        var dict = (defaults.dictionary(forKey: taskFilterStorageKey) as? [String: String]) ?? [:]
        dict[scopeKey] = filter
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
