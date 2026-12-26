import AppKit
import Foundation
import SwiftUI

enum CalmRailRoute: Equatable {
    case home, project(String), task(Int), view(String), addons, alwaysOn, coach, orchestrator
}

struct CalmRailProjectSummary: Identifiable, Equatable {
    var id: String { slug.isEmpty ? "_general" : slug }
    let slug, label: String
    let totalCount, waitingCount, activeCount: Int
    let latestUpdated: Int64
    let focusTaskId: Int?
}

struct CalmRailSessionGroup: Identifiable, Equatable {
    let id: String
    let title: String
    let harness: String
    let representative: TaskItem
    let tasks: [TaskItem]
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

@MainActor enum CalmRailModel {
    static let readableColumnMaxWidth: CGFloat = 740

    static func cleanTitle(_ raw: String) -> String {
        raw.replacingOccurrences(of: #"^\s*\[(?:blocked|working|done|scheduled|queued)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive])
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func transferButtonLabel(for t: TaskItem) -> String {
        t.isExternalSession ? "Transfer to Hive" : "Resume in External"
    }

    static func transferDirection(for t: TaskItem) -> String {
        t.isExternalSession ? "to_hive" : "to_external"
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

    static func buildProjects(tasks: [TaskItem], projects: [ProjectItem]) -> [CalmRailProjectSummary] {
        let live = tasks.filter { $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs") }
        let grouped = Dictionary(grouping: live) { canonicalProjectSlug($0.project, projects: projects) }
        var slugs = Set(grouped.keys)
        for p in projects where !p.slug.isEmpty { slugs.insert(p.slug) }
        return slugs.compactMap { slug in
            let list = (grouped[slug] ?? []).sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
            if list.isEmpty && slug.isEmpty { return nil }
            let w = list.filter { $0.status == "needs" }.count
            let a = list.filter { ["working", "open", "queued", "idle", "waiting_on"].contains($0.status) }.count
            return CalmRailProjectSummary(
                slug: slug,
                label: projectLabel(for: slug, projects: projects),
                totalCount: list.count,
                waitingCount: w,
                activeCount: a,
                latestUpdated: list.first?.updated ?? 0,
                focusTaskId: (list.first { $0.status == "needs" } ?? list.first { $0.status == "working" } ?? list.first)?.id
            )
        }.sorted {
            ($0.waitingCount > 0 ? 0 : 1, $0.activeCount > 0 ? 0 : 1, -$0.latestUpdated, $0.label.lowercased())
                < ($1.waitingCount > 0 ? 0 : 1, $1.activeCount > 0 ? 0 : 1, -$1.latestUpdated, $1.label.lowercased())
        }
    }

    static func groupProjectTasks(_ rows: [TaskItem]) -> (groups: [CalmRailSessionGroup], standalone: [TaskItem], agentCount: Int) {
        var order: [String] = []
        var buckets: [String: [TaskItem]] = [:]
        for t in rows {
            let k = t.groupKey
            if buckets[k] == nil { order.append(k) }
            buckets[k, default: []].append(t)
        }
        var groups: [CalmRailSessionGroup] = []
        var standalone: [TaskItem] = []
        for k in order {
            guard let list = buckets[k], !list.isEmpty else { continue }
            if list.count >= 2 {
                let rep = list.first { $0.status == "needs" } ?? list.first { $0.status == "working" } ?? list[0]
                let sessTitle = cleanTitle(rep.displayTitle.isEmpty ? rep.title : rep.displayTitle)
                groups.append(CalmRailSessionGroup(
                    id: k,
                    title: sessTitle.isEmpty ? "Agent session" : sessTitle,
                    harness: rep.harness,
                    representative: rep,
                    tasks: list,
                    latestUpdated: list.map(\.updated).max() ?? rep.updated
                ))
            } else {
                standalone.append(list[0])
            }
        }
        return (groups, standalone, order.count)
    }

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
    @discardableResult func transferSession(_ task: TaskItem) async -> Bool {
        guard task.id > 0 else { return false }
        let dir = CalmRailModel.transferDirection(for: task)
        let target = task.isExternalSession ? "hive" : "external"
        guard let res = await api("POST", "/api/sessions/\(task.id)/transfer", body: ["direction": dir, "target": target, "session_id": task.id], timeout: 30) as? [String: Any] else { return false }
        if let cmd = res["cli_command"] as? String, !cmd.isEmpty {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(cmd, forType: .string)
            flash("Transferred to external — resume command copied")
        } else {
            flash((res["message"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (task.isExternalSession ? "Transferred session to Hive" : "Resumed session in external harness"))
        }
        refreshState()
        refreshChat()
        return true
    }
}

struct CalmRailV5RootView: View {
    @ObservedObject var s: IdeStore
    @State private var route: CalmRailRoute = .home
    @State private var projFilter = "active"
    @State private var projQuery = ""
    @State private var viewQuery = ""
    @State private var showFullKB = false
    @State private var addonsTab = 0
    @State private var homeDayTab = 0
    @State private var showQuietProj = false
    @State private var showAllActive = false
    @State private var showSessionTasks = false
    @State private var addingOwner = false
    @State private var ownerDraft = ""
    @State private var expandedKey: String? = nil
    @State private var showSettingsModal = false
    @State private var transferringId: Int? = nil
    @State private var keepUnreadIds: Set<Int> = []
    @State private var pendingQuote: (id: Int, text: String)?
    @State private var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State private var pendingAttachments: [PendingAttachmentItem] = []
    @State private var focusToken = 0

    private var projectsList: [CalmRailProjectSummary] { CalmRailModel.buildProjects(tasks: s.allTasks, projects: s.projects) }
    private var viewsList: [CalmRailViewCollection] { CalmRailModel.buildViews(objects: s.objects, facts: s.facts, now: s.now) }
    private var activeProjectSlug: String? {
        switch route {
        case .project(let sl): return sl
        case .task(let tid):
            guard let t = s.allTasks.first(where: { $0.id == tid }) ?? s.loadedTask else { return nil }
            return CalmRailModel.canonicalProjectSlug(t.project, projects: s.projects)
        default: return nil
        }
    }

    private func openTask(_ id: Int) {
        route = .task(id)
        showSessionTasks = false
        s.open(task: id)
        s.activeOutcomeTaskId = id
        if let t = s.allTasks.first(where: { $0.id == id }), !t.clarifyFields.isEmpty || !t.hasView { s.sessionTab = .tasks }
        s.fetchTaskOutcome(id)
        s.markPanelTaskReadImmediately(id)
    }

    private func openHome() { route = .home; s.openHive() }
    private func closeSettings() { showSettingsModal = false; if [.devices, .accounts, .rules].contains(s.page) { s.page = .agents } }
    private func addQuote(_ q: String) { let t = q.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; focusToken += 1; pendingQuote = (focusToken, t) }
    private func addElement(_ r: WorkspaceElementRef) { focusToken += 1; pendingElement = (focusToken, r) }
    private func addAttach(_ u: URL) { focusToken += 1; pendingAttachments.append(.init(id: focusToken, url: u)) }
    private func runTransfer(_ t: TaskItem) { guard transferringId == nil else { return }; transferringId = t.id; Task { _ = await s.transferSession(t); transferringId = nil } }

    var body: some View {
        HStack(spacing: 0) {
            leftRail.frame(width: 232).background(Ink.side)
            Rectangle().fill(Ink.line).frame(width: 1)
            VStack(spacing: 0) {
                if !s.serverOnline || s.tccNotice || s.savedVmBackup != nil { ConnectionBanner(s: s).padding(.top, 10) }
                mainCanvas.frame(maxWidth: .infinity, maxHeight: .infinity)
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
            }
        }
        .onAppear { syncFromStore() }
        .onChange(of: s.page) { _, _ in syncFromStore() }
        .onChange(of: s.selectedChat) { _, next in if s.page == .chat, let tid = next { route = .task(tid) } }
    }

    private func syncFromStore() {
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
            route = s.viewingOrchestrator ? .orchestrator : (s.selectedChat.map { .task($0) } ?? .home)
        case .agents:
            if case .task = route { route = .home }
            else if route == .coach || route == .orchestrator { route = .home }
        }
    }

    private var leftRail: some View {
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
                            let on = activeProjectSlug == p.slug && (route == .project(p.slug) || { if case .task = route { return true }; return false }())
                            railItem(
                                p.label,
                                dot: (p.waitingCount > 0 || p.activeCount > 0) ? Ink.honey : Ink.strong,
                                active: on,
                                meta: p.waitingCount > 0 ? "\(p.waitingCount)" : (p.activeCount > 0 ? "\(p.activeCount) active" : "\(p.totalCount)"),
                                accent: p.waitingCount > 0
                            ) {
                                projQuery = ""
                                projFilter = (p.waitingCount > 0 || p.activeCount > 0) ? "active" : "all"
                                route = .project(p.slug)
                            }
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
                railNav("Always-On", icon: "dot.radiowaves.left.and.right", active: route == .alwaysOn, meta: "\(s.alwaysOnAgents.count)") { route = .alwaysOn }
                railNav("Settings", icon: "gearshape", active: showSettingsModal, meta: "⌘,") { showSettingsModal = true }
            }
        }.padding(.top, 38).padding(.horizontal, 12).padding(.bottom, 12)
    }

    private func railNav(_ title: String, icon: String, active: Bool, meta: String, accent: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 9) {
                Image(systemName: icon).font(.system(size: 13, weight: .medium)).foregroundStyle(active ? Ink.honey : Ink.faint).frame(width: 16)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(active ? Ink.text : Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                if !meta.isEmpty { Text(meta).font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle((accent || active) ? Ink.honey : Ink.faint) }
            }.padding(.horizontal, 9).frame(height: 31).background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 8)).contentShape(RoundedRectangle(cornerRadius: 8))
        }.buttonStyle(HandPlain()).handCursor()
    }

    private func railItem(_ title: String, dot: Color, active: Bool, meta: String, accent: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 8) {
                Circle().fill(dot).frame(width: 6, height: 6)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(active ? Ink.text : Ink.muted).lineLimit(1)
                Spacer(minLength: 4)
                if !meta.isEmpty { Text(meta).font(Ink.metaFont.monospacedDigit()).foregroundStyle(accent ? Ink.honey : Ink.faint) }
            }.padding(.horizontal, 9).frame(height: 29).background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 7)).contentShape(RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(HandPlain()).handCursor().help(title)
    }

    private func zeroSubtitleRow(dot: Color? = nil, title: String, right: String, exception: Bool = false, alert: Bool = false, selected: Bool = false, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 10) {
                if let dot { Circle().fill(dot).frame(width: 6, height: 6) }
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(selected ? Ink.honey : Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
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

    private func transferButton(for t: TaskItem) -> some View {
        let busy = transferringId == t.id
        return Button { runTransfer(t) } label: {
            HStack(spacing: 5) {
                if busy { Spinner() } else { Image(systemName: t.isExternalSession ? "arrow.down.left.circle" : "arrow.up.right.circle").font(.system(size: 11.5, weight: .medium)) }
                Text(CalmRailModel.transferButtonLabel(for: t)).font(Ink.metaFont(.medium))
            }.foregroundStyle(Ink.text).padding(.horizontal, 10).frame(height: 28)
                .background(Ink.card, in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.strong))
                .contentShape(RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(HandPlain()).handCursor().disabled(busy).fixedSize()
    }

    private func centeredCanvas<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) { content() }
                .frame(maxWidth: CalmRailModel.readableColumnMaxWidth, alignment: .leading)
                .padding(.horizontal, 28).padding(.top, 26).padding(.bottom, 56)
                .frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
    }

    @ViewBuilder private var mainCanvas: some View {
        switch route {
        case .home: homeCanvas
        case .project(let sl): projectCanvas(slug: sl)
        case .task(let tid): taskCanvas(tid: tid)
        case .view(let vid): viewCanvas(vid: vid)
        case .addons: addonsCanvas
        case .alwaysOn: alwaysOnCanvas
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
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    Text("Orchestrator").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                    Spacer()
                }.padding(.horizontal, 24).frame(height: 46)
                Hair()
                ChatHistoryDropHost(s: s, onQuote: addQuote, attach: addAttach, failed: { s.statusNote = "Couldn't read dropped picture" })
            }
        }
    }

    private var homeCanvas: some View {
        let live = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs") && !$0.isOwnerTask }
        let waiting = live.filter { $0.status == "needs" }.sorted { $0.updated > $1.updated }
        let working = live.filter { $0.status == "working" }.sorted { $0.updated > $1.updated }
        let feed = waiting + working
        let shownFeed = showAllActive ? feed : Array(feed.prefix(8))
        let sched = s.lifePlanner.items.filter { $0.status != "dismissed" }
        let owner = s.openOwnerTasks
        let dateFmt: String = { let f = DateFormatter(); f.dateFormat = "EEEE, MMM d"; return f.string(from: Date()) }()
        return centeredCanvas {
            HStack(alignment: .firstTextBaseline) {
                Text(dateFmt).font(Ink.titleFont).foregroundStyle(Ink.text)
                Spacer()
                Text("\(waiting.count) waiting on you, \(working.count) running").font(Ink.bodyFont.monospacedDigit()).foregroundStyle(Ink.muted)
            }
            HomeComposer(s: s)
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Active tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                    Spacer()
                    Text("\(feed.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                }
                Card {
                    if shownFeed.isEmpty {
                        Text("No active tasks right now.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                    }
                    ForEach(Array(shownFeed.enumerated()), id: \.element.id) { idx, t in
                        if idx > 0 { Hair() }
                        let m = CalmRailModel.rowMeta(for: t, now: s.now, projectLabel: CalmRailModel.projectLabel(for: t.project, projects: s.projects))
                        zeroSubtitleRow(dot: t.status == "needs" ? Ink.honey : Ink.strong, title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTask(t.id) }
                    }
                }
                if feed.count > 8 {
                    Button(showAllActive ? "Show fewer" : "Show \(feed.count - 8) more") { showAllActive.toggle() }
                        .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                }
            }
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    HStack(spacing: 4) {
                        filterPill("Your day (\(sched.count))", active: homeDayTab == 0) { homeDayTab = 0 }
                        filterPill("Owner tasks (\(owner.count))", active: homeDayTab == 1) { homeDayTab = 1 }
                    }
                    Spacer()
                    Button(addingOwner ? "Cancel" : "+ Add") { addingOwner.toggle() }
                        .buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                }
                if addingOwner {
                    HStack(spacing: 8) {
                        Field(prompt: "Add a personal task…", text: $ownerDraft) {
                            let t = ownerDraft.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }
                            ownerDraft = ""; addingOwner = false; s.addOwnerTask(t)
                        }
                        Button("Add task") {
                            let t = ownerDraft.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }
                            ownerDraft = ""; addingOwner = false; s.addOwnerTask(t)
                        }.buttonStyle(Pill(primary: true)).disabled(ownerDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
                Card {
                    if homeDayTab == 0 {
                        if sched.isEmpty { Text("No scheduled blocks yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                        ForEach(Array(sched.prefix(8).enumerated()), id: \.element.id) { idx, item in
                            if idx > 0 { Hair() }
                            zeroSubtitleRow(dot: Ink.strong, title: CalmRailModel.cleanTitle(item.title), right: item.start.isEmpty ? item.due : String(item.start.prefix(16))) {
                                s.openCoach("schedule"); route = .coach
                            }
                        }
                    } else {
                        if owner.isEmpty { Text("No open owner tasks.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                        ForEach(Array(owner.prefix(8).enumerated()), id: \.element.id) { idx, ot in
                            if idx > 0 { Hair() }
                            zeroSubtitleRow(dot: Ink.strong, title: CalmRailModel.cleanTitle(ot.title), right: CalmRailModel.projectLabel(for: ot.project, projects: s.projects)) { openTask(ot.id) }
                        }
                    }
                }
            }
        }
    }

    private func projectCanvas(slug: String) -> some View {
        let canon = CalmRailModel.canonicalProjectSlug(slug, projects: s.projects)
        let label = CalmRailModel.projectLabel(for: canon, projects: s.projects)
        let all = s.allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs")
                && CalmRailModel.canonicalProjectSlug($0.project, projects: s.projects) == canon
        }.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        let waiting = all.filter { $0.status == "needs" }
        let active = all.filter { ["needs", "working", "open", "queued", "idle", "waiting_on"].contains($0.status) }
        let done = all.filter { $0.status == "done" }
        let base = projFilter == "waiting" ? waiting : (projFilter == "active" ? active : (projFilter == "done" ? done : all))
        let q = projQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let rows = q.isEmpty ? base : base.filter { "\($0.title) \($0.displayTitle) #\($0.id)".lowercased().contains(q) }
        let grouped = CalmRailModel.groupProjectTasks(Array(rows.prefix(80)))
        let focus = waiting.first ?? active.first ?? all.first
        let summaryText = rows.isEmpty ? "No tasks" : "\(grouped.agentCount) \(grouped.agentCount == 1 ? "agent" : "agents"), \(rows.count) \(rows.count == 1 ? "task" : "tasks")"
        return VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(label).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                Spacer(minLength: 8)
                HStack(spacing: 4) {
                    filterPill("Active (\(active.count))", active: projFilter == "active") { projFilter = "active" }
                    filterPill("Waiting (\(waiting.count))", active: projFilter == "waiting") { projFilter = "waiting" }
                    filterPill("Completed (\(done.count))", active: projFilter == "done") { projFilter = "done" }
                    filterPill("All (\(all.count))", active: projFilter == "all") { projFilter = "all" }
                }
                if grouped.groups.isEmpty, let focus { transferButton(for: focus) }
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
                if rows.isEmpty {
                    Card { Text("No tasks in this filter.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                } else {
                    ForEach(grouped.groups) { grp in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 8) {
                                Text("Agent — \(grp.title)").font(Ink.subheadFont).foregroundStyle(Ink.text).lineLimit(1).help(grp.title)
                                Text("\(grp.harness), \(grp.tasks.count) tasks").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize()
                                Spacer(minLength: 8)
                                transferButton(for: grp.representative)
                            }
                            Card {
                                ForEach(Array(grp.tasks.enumerated()), id: \.element.id) { idx, t in
                                    if idx > 0 { Hair() }
                                    let m = CalmRailModel.rowMeta(for: t, now: s.now)
                                    zeroSubtitleRow(dot: t.status == "needs" ? Ink.honey : (t.status == "working" ? Ink.muted : Ink.strong), title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTask(t.id) }
                                }
                            }
                        }
                    }
                    if !grouped.standalone.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            if !grouped.groups.isEmpty {
                                HStack {
                                    Text("Other tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                    Spacer()
                                    Text("\(grouped.standalone.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                }
                            }
                            Card {
                                ForEach(Array(grouped.standalone.enumerated()), id: \.element.id) { idx, t in
                                    if idx > 0 { Hair() }
                                    let m = CalmRailModel.rowMeta(for: t, now: s.now)
                                    zeroSubtitleRow(dot: t.status == "needs" ? Ink.honey : (t.status == "working" ? Ink.muted : Ink.strong), title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTask(t.id) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    private func taskCanvas(tid: Int) -> some View {
        let item = s.allTasks.first { $0.id == tid } ?? (s.loadedTask?.id == tid ? s.loadedTask : nil) ?? s.task
        let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects)
        let projLabel = CalmRailModel.projectLabel(for: slug, projects: s.projects)
        let rawSessTasks = item.flatMap { t in s.sessions.first { $0.id == t.groupKey }?.tasks } ?? []
        let sessTasks = IdeStore.sortPanelTasks(rawSessTasks.filter { $0.status != "dropped" })
        let crumbTitle = item.map { CalmRailModel.cleanTitle($0.title.isEmpty ? $0.displayTitle : $0.title) } ?? "Task"
        let agentSessionTitle = item.map { CalmRailModel.cleanTitle($0.displayTitle.isEmpty ? $0.title : $0.displayTitle) } ?? ""
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Button(projLabel) { route = .project(slug) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(crumbTitle).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.tail).help(crumbTitle)
                Spacer(minLength: 8)
                if let item {
                    if sessTasks.count > 1 {
                        Button { showSessionTasks.toggle() } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "checklist").font(.system(size: 11, weight: .medium))
                                Text("Tasks (\(sessTasks.count))").font(Ink.metaFont(.medium).monospacedDigit())
                                Image(systemName: showSessionTasks ? "chevron.up" : "chevron.down").font(.system(size: 9, weight: .semibold))
                            }.foregroundStyle(showSessionTasks ? Ink.honey : Ink.muted)
                                .padding(.horizontal, 10).frame(height: 28)
                                .background(showSessionTasks ? Ink.honeyBg : Ink.card, in: RoundedRectangle(cornerRadius: 7))
                                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(showSessionTasks ? Ink.honey.opacity(0.4) : Ink.line))
                                .contentShape(RoundedRectangle(cornerRadius: 7))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Show all \(sessTasks.count) tasks in this agent session")
                    }
                    transferButton(for: item)
                    HStack(spacing: 2) {
                        if item.hasView { tabButton("Live App", on: s.sessionTab == .workspace) { s.sessionTab = .workspace } }
                        tabButton("Task", on: item.hasView ? s.sessionTab == .tasks : s.sessionTab != .activity) { s.sessionTab = .tasks }
                        tabButton("Logs", on: s.sessionTab == .activity) { s.sessionTab = .activity; s.refreshChat() }
                    }.padding(3).background(Ink.card, in: Capsule())
                    OverflowMenuButton(help: "Session actions") { close in
                        if item.status == "working" || item.status == "open" {
                            DarkPopoverRow(title: "Pause", icon: "pause") { close(); s.pauseTask(item.id) }
                        } else if item.status == "idle" {
                            DarkPopoverRow(title: "Resume", icon: "play") { close(); s.resumeTask(item.id) }
                        }
                        DarkPopoverRow(title: item.pinned ? "Unpin from Home" : "Pin to Home", icon: item.pinned ? "pin.slash" : "pin") { close(); s.setPinned(item, pinned: !item.pinned) }
                        DarkPopoverRow(title: "Rename session…", icon: "pencil") { close(); s.promptRenameTask(item) }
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
                            DarkPopoverRow(title: "Retire session…", icon: "archivebox", destructive: true) { close(); s.retireTask(item.id, title: item.displayTitle) }
                        }
                    }
                }
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if showSessionTasks && sessTasks.count > 1 {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        Text("Agent — \(agentSessionTitle)").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1)
                        Spacer()
                        Text("\(sessTasks.count) tasks in this session").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                    }
                    ScrollView {
                        Card {
                            ForEach(Array(sessTasks.enumerated()), id: \.element.id) { idx, st in
                                if idx > 0 { Hair() }
                                let m = CalmRailModel.rowMeta(for: st, now: s.now)
                                zeroSubtitleRow(
                                    dot: st.status == "needs" ? Ink.honey : (st.status == "working" ? Ink.muted : (st.status == "done" ? Ink.good : Ink.strong)),
                                    title: m.title,
                                    right: m.rightText,
                                    exception: m.isException,
                                    alert: m.isAlert,
                                    selected: st.id == tid
                                ) { openTask(st.id) }
                            }
                        }
                    }.scrollIndicators(.never).frame(maxHeight: 260)
                }
                .frame(maxWidth: CalmRailModel.readableColumnMaxWidth, alignment: .leading)
                .padding(.horizontal, 24).padding(.vertical, 12)
                .frame(maxWidth: .infinity)
                .background(Ink.side.opacity(0.65))
                Hair()
            }
            if let item {
                if s.sessionTab == .activity {
                    ChatHistoryDropHost(s: s, onQuote: addQuote, attach: addAttach, failed: { s.statusNote = "Couldn't read dropped picture" })
                } else if item.hasView && s.sessionTab == .workspace {
                    ObjectiveDashboardView(t: item, onQuote: addQuote, onPickElement: addElement, onDropFile: addAttach, s: s).id(item.id)
                } else {
                    TaskOutcomeWorkspaceView(
                        item: item,
                        sessionTasks: sessTasks,
                        keptUnread: keepUnreadIds.contains(item.id),
                        centeredMaxWidth: CalmRailModel.readableColumnMaxWidth,
                        s: s,
                        onQuote: addQuote,
                        onSelectTask: { openTask($0) },
                        onToggleKeepUnread: {
                            if keepUnreadIds.contains(item.id) { keepUnreadIds.remove(item.id) }
                            else { keepUnreadIds.insert(item.id); s.setTaskReviewed(item, reviewed: false) }
                        }
                    ).id(item.id)
                }
                Composer(s: s, files: s.filesBinding(for: s.activeDraftKey), pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, fullWidth: false)
                    .frame(maxWidth: CalmRailModel.readableColumnMaxWidth + 56).frame(maxWidth: .infinity)
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading task…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func viewCanvas(vid: String) -> some View {
        let col = viewsList.first { $0.id == vid } ?? viewsList[0]
        let q = viewQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let rows = q.isEmpty ? col.items : col.items.filter { "\($0.title) \($0.meta) \($0.body)".lowercased().contains(q) }
        return VStack(spacing: 0) {
            if showFullKB {
                HStack(spacing: 10) {
                    Text(col.label).font(Ink.subheadFont)
                    Spacer()
                    filterPill("List", active: false) { showFullKB = false }
                    filterPill("Full KB", active: true) { showFullKB = true }
                }.padding(.horizontal, 24).frame(height: 46)
                Hair()
                EmbeddedSingleKBView(tab: col.kbTab, version: s.lifeViewRev)
            } else {
                centeredCanvas {
                    HStack(spacing: 10) {
                        Text(col.label).font(Ink.titleFont).foregroundStyle(Ink.text)
                        Text("\(rows.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                        Spacer()
                        FilterField(prompt: "Filter \(col.label.lowercased())…", text: $viewQuery)
                        HStack(spacing: 4) {
                            filterPill("List", active: !showFullKB) { showFullKB = false }
                            filterPill("Full KB", active: showFullKB) { showFullKB = true }
                        }
                    }
                    Card {
                        if rows.isEmpty { Text("No items yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                        ForEach(Array(rows.prefix(80).enumerated()), id: \.element.id) { idx, e in
                            if idx > 0 { Hair() }
                            let exp = expandedKey == e.id
                            zeroSubtitleRow(title: e.title, right: e.meta) { expandedKey = exp ? nil : e.id }
                            if exp && !e.body.isEmpty {
                                Text(e.body).font(Ink.bodyFont).foregroundStyle(Ink.muted).textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(.horizontal, 16).padding(.vertical, 12).background(Ink.hover.opacity(0.45))
                            }
                        }
                    }
                }
            }
        }
    }

    private var addonsCanvas: some View {
        Group {
            if s.activeAppSlug != nil {
                AppsPage(s: s)
            } else {
                let list = addonsTab == 0 ? s.apps : (s.market ?? [])
                centeredCanvas {
                    HStack(spacing: 10) {
                        Text("Add-ons").font(Ink.titleFont).foregroundStyle(Ink.text)
                        Spacer()
                        HStack(spacing: 4) {
                            filterPill("Installed (\(s.apps.count))", active: addonsTab == 0) { addonsTab = 0; expandedKey = nil }
                            filterPill("Marketplace (\((s.market ?? []).count))", active: addonsTab == 1) { addonsTab = 1; expandedKey = nil; if s.market == nil { s.searchMarket("") } }
                        }
                    }
                    Card {
                        if list.isEmpty { Text(addonsTab == 0 ? "No installed add-ons yet." : "Loading Marketplace…").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                        ForEach(Array(list.enumerated()), id: \.element.id) { idx, a in
                            if idx > 0 { Hair() }
                            let exp = expandedKey == "app:\(a.slug)", inst = s.apps.contains { $0.slug == a.slug }
                            HStack(spacing: 8) {
                                zeroSubtitleRow(title: CalmRailModel.cleanTitle(a.name), right: inst ? "Installed" : (a.votes > 0 ? "▲ \(a.votes)" : "Add-on")) { expandedKey = exp ? nil : "app:\(a.slug)" }
                                if addonsTab == 1 && !inst { Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill(primary: true)).padding(.trailing, 12) }
                            }
                            if exp {
                                VStack(alignment: .leading, spacing: 10) {
                                    if !a.description.isEmpty { Text(a.description).font(Ink.bodyFont).foregroundStyle(Ink.muted).textSelection(.enabled) }
                                    HStack(spacing: 8) {
                                        if inst {
                                            Button("Open") { s.openApp(a.slug) }.buttonStyle(Pill(primary: true))
                                            Button("Open in Browser ↗") { s.openAppInBrowser(a.slug) }.buttonStyle(Pill())
                                            Button("Remove") { s.deleteApp(a.slug); expandedKey = nil }.buttonStyle(Pill())
                                        } else {
                                            Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill(primary: true))
                                        }
                                    }
                                }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.vertical, 12).background(Ink.hover.opacity(0.45))
                            }
                        }
                    }
                }
            }
        }
    }

    private var alwaysOnCanvas: some View {
        centeredCanvas {
            HStack {
                Text("Always-On").font(Ink.titleFont).foregroundStyle(Ink.text)
                Spacer()
                Text("\(s.alwaysOnAgents.count) active").font(Ink.bodyFont.monospacedDigit()).foregroundStyle(Ink.muted)
            }
            Card {
                if s.alwaysOnAgents.isEmpty { Text("No background monitors running.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                ForEach(Array(s.alwaysOnAgents.enumerated()), id: \.element.id) { idx, a in
                    if idx > 0 { Hair() }
                    zeroSubtitleRow(dot: a.status != "paused" ? Ink.good : Ink.strong, title: a.name, right: a.lastRunAt > 0 ? IdeStore.ago(s.now, a.lastRunAt) : a.statusLabel) {
                        if a.id == "orchestrator" { s.openOrchestrator(); route = .orchestrator }
                        else if a.activeTaskId > 0 { openTask(a.activeTaskId) }
                    }
                }
            }
            if !s.specialists.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Specialists").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        Text("\(s.specialists.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                    }
                    Card {
                        ForEach(Array(s.specialists.enumerated()), id: \.element.itemKey) { idx, sp in
                            if idx > 0 { Hair() }
                            let exp = expandedKey == sp.itemKey
                            zeroSubtitleRow(dot: sp.status == "active" ? Ink.honey : Ink.strong, title: sp.title, right: sp.status == "active" ? "Active" : "Dormant") { expandedKey = exp ? nil : sp.itemKey }
                            if exp {
                                HStack(spacing: 10) {
                                    Text(sp.description.isEmpty ? sp.projects.joined(separator: ", ") : sp.description).font(Ink.bodyFont).foregroundStyle(Ink.muted).frame(maxWidth: .infinity, alignment: .leading)
                                    Button(sp.taskId > 0 ? "Open" : "Summon") { s.summonSpecialist(sp) }.buttonStyle(Pill(primary: true))
                                }.padding(.horizontal, 16).padding(.vertical, 12).background(Ink.hover.opacity(0.45))
                            }
                        }
                    }
                }
            }
        }
    }
}
