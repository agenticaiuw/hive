import SwiftUI

struct CalmRailProjectSummary: Identifiable, Equatable {
    var id: String { slug.isEmpty ? "_general" : slug }
    let slug, label: String
    let totalCount, waitingCount, activeCount, doneCount, unreadDoneCount: Int
    let latestUpdated: Int64
    let focusTaskId: Int?
    let focusTask: TaskItem?
    let isCloud: Bool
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
        let leadTitle: String = {
            if isNamedProject(canon) {
                let raw = chosen.title.trimmingCharacters(in: .whitespacesAndNewlines)
                if raw.isEmpty || raw.lowercased() == "\(label.lowercased()) workspace" || raw.lowercased().hasPrefix("\(label.lowercased()) (") {
                    return label
                }
                return raw
            }
            return chosen.title
        }()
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
            waitingCount: sortedLeadTasks.filter { $0.status == "needs" }.count,
            workingCount: sortedLeadTasks.filter { $0.status == "working" }.count,
            activeCount: sortedLeadTasks.filter { activeAgentStatuses.contains($0.status) }.count,
            doneCount: sortedLeadTasks.filter { $0.status == "done" }.count,
            unreadDoneCount: sortedLeadTasks.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count,
            hasError: sortedLeadTasks.contains { $0.status == "needs" && $0.effectiveNeedsIsError },
            hasView: sortedLeadTasks.contains { $0.hasView },
            latestUpdated: sortedLeadTasks.reduce(chosen.latestUpdated) { max($0, $1.updated) }
        )
        let secondary: [SubagentItem] = agents.filter { ag in
            ag.id != chosen.id && ag.tasks.contains { !isHealthyExternalProjectTask($0) }
        }.map { ag in
            let rep = ag.representative
            let sid = rep.agentId > 0 ? "agent-\(rep.agentId)" : "task-\(rep.id)"
            let st = ag.hasError ? "error" : (ag.workingCount > 0 ? "working" : (ag.waitingCount > 0 ? "needs" : rep.status))
            let summary = rep.outcome.isEmpty ? rep.progress : rep.outcome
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
                hasHistory: true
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
            return .init(title: title, rightText: t.effectiveNeedsIsError ? "Needs attention" : "Waiting", isException: true, isAlert: t.effectiveNeedsIsError)
        }
        if t.status == "working" {
            return .init(title: title, rightText: projectLabel.isEmpty ? "Running" : projectLabel, isException: false, isAlert: false)
        }
        if t.status == "waiting_on" {
            return .init(title: title, rightText: "Up next", isException: false, isAlert: false)
        }
        let ago = t.updated > 0 ? IdeStore.ago(now, t.updated) : ""
        return .init(title: title, rightText: ago.isEmpty ? t.statusLabel : ago, isException: false, isAlert: false)
    }

    static func projectLabel(for slug: String, projects: [ProjectItem]) -> String {
        let c = canonicalProjectSlug(slug, projects: projects)
        if c.isEmpty { return "General" }
        return projects.first(where: { $0.slug == c }).map { $0.title.isEmpty ? $0.slug : $0.title }
            ?? c.replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ").capitalized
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
            let pp = p.path.trimmingCharacters(in: .whitespacesAndNewlines)
            let pNorm = (pp.hasSuffix("/") && pp.count > 1 ? String(pp.dropLast()) : pp).lowercased()
            if !pNorm.isEmpty, projByPath[pNorm] == nil { projByPath[pNorm] = p }
        }
        func resolveSlug(_ raw: String) -> String {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return "" }
            let low = trimmed.lowercased()
            let norm = (trimmed.hasSuffix("/") && trimmed.count > 1 ? String(trimmed.dropLast()) : trimmed).lowercased()
            if let hit = projBySlug[low] ?? projByTitle[low] ?? projByPath[norm] { return hit.slug }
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
        for p in projects where !p.slug.isEmpty { slugs.insert(p.slug) }
        return slugs.compactMap { slug in
            let list = (grouped[slug] ?? []).sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
            if list.isEmpty && slug.isEmpty { return nil }
            let projItem = projBySlug[slug.lowercased()]
            let agentOnly = list.filter { !$0.isOwnerTask }
            let w = agentOnly.filter { $0.status == "needs" }.count
            let a = agentOnly.filter { activeAgentStatuses.contains($0.status) }.count
            let d = agentOnly.filter { $0.status == "done" }.count
            let ud = agentOnly.filter { $0.status == "done" && IdeStore.isPanelTaskUnread($0) }.count
            let leadAid = projItem?.leadAgentId ?? 0
            let leadPool = leadAid > 0 ? agentOnly.filter { $0.agentId == leadAid } : []
            let repPool = leadPool.isEmpty ? agentOnly : leadPool
            let focusTask = repPool.first { $0.status == "needs" }
                ?? repPool.first { $0.status == "working" }
                ?? repPool.first
                ?? list.first
            let isCloud = rowIsCloud(project: projItem, focusTask: focusTask, vmConnected: vmConnected)
            let label = slug.isEmpty
                ? "General"
                : (projItem.map { $0.title.isEmpty ? $0.slug : $0.title }
                    ?? slug.replacingOccurrences(of: "-", with: " ").replacingOccurrences(of: "_", with: " ").capitalized)
            return CalmRailProjectSummary(
                slug: slug,
                label: label,
                totalCount: agentOnly.count,
                waitingCount: w,
                activeCount: a,
                doneCount: max(d, projItem?.doneCount ?? 0),
                unreadDoneCount: max(ud, projItem?.unreadDoneCount ?? 0),
                latestUpdated: list.first?.updated ?? 0,
                focusTaskId: focusTask?.id,
                focusTask: focusTask,
                isCloud: isCloud
            )
        }.sorted {
            ($0.waitingCount > 0 ? 0 : 1, $0.activeCount > 0 ? 0 : 1, -$0.latestUpdated, $0.label.lowercased())
                < ($1.waitingCount > 0 ? 0 : 1, $1.activeCount > 0 ? 0 : 1, -$1.latestUpdated, $1.label.lowercased())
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
            return ("\(unreadDone) done", Ink.good, false, true)
        }
        if done > 0 {
            return ("\(done)", active > 0 ? Ink.muted : Ink.strong, false, false)
        }
        return (fallback, active > 0 ? Ink.muted : Ink.strong, false, false)
    }
}
