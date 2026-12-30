import AppKit
import Foundation
import SwiftUI

private struct RuntimeSubtitleButton: View {
    let iconName, label, fullStatus: String
    let isBusy, vmConnected: Bool
    let item: TaskItem?
    let onMac, onCloud, onTransfer: () -> Void
    @State private var open = false

    var body: some View {
        Button { open.toggle() } label: {
            HStack(spacing: 5) {
                if isBusy { Spinner() } else { Image(systemName: iconName).font(.system(size: 11, weight: .medium)) }
                Text(label).font(Ink.metaFont).lineLimit(1)
            }.foregroundStyle(isBusy ? Ink.honey : Ink.faint).padding(.horizontal, 4).frame(height: 24).contentShape(Rectangle())
        }
        .buttonStyle(HandPlain()).handCursor().help(fullStatus)
        .popover(isPresented: $open, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 3) {
                Text(fullStatus).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 10).padding(.vertical, 5)
                if let item {
                    if item.isExternalSession {
                        Hair().padding(.vertical, 2)
                        DarkPopoverRow(title: "Transfer to Hive", icon: "arrow.down.left.circle") { open = false; onTransfer() }
                    }
                    if vmConnected {
                        Hair().padding(.vertical, 2)
                        DarkPopoverRow(title: "Run Local on Mac", icon: "laptopcomputer") { open = false; onMac() }
                        DarkPopoverRow(title: "Hand off to Cloud VM", icon: "cloud") { open = false; onCloud() }
                    }
                }
            }.padding(6).frame(minWidth: 200).background(Ink.card).preferredColorScheme(.dark)
        }
    }
}

private struct SessionTimelineScrollWrapper<Content: View>: View {
    @ObservedObject var s: IdeStore
    @ObservedObject private var tl = PromptTimelineStore.shared
    let timelineScopeKey: String
    let isPromptsTab: Bool
    let isProjectScoped: Bool
    let taskId: Int?
    let fallbackTasks: [TaskItem]
    let sortedSubs: [SubagentItem]
    @ViewBuilder let content: () -> Content
    // scrolledTimelineScope locks ONLY once real server timeline prompts (never empty/fallback) have rendered.
    @State private var scrolledTimelineScope = ""
    @State private var scrolledFallbackScope = ""
    @State private var lastTimelineHeadId = ""
    @State private var lastTimelineTailId = ""
    @State private var lastTimelineCount = 0

    private func scrollToBottom(_ proxy: ScrollViewProxy, animated: Bool = false) {
        DispatchQueue.main.async {
            if animated { withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo("v5-prompt-timeline-bottom", anchor: .bottom) } }
            else { proxy.scrollTo("v5-prompt-timeline-bottom", anchor: .bottom) }
        }
    }

    private func scrollToAnchor(_ proxy: ScrollViewProxy, id: String) {
        guard !id.isEmpty else { return }
        DispatchQueue.main.async { proxy.scrollTo(id, anchor: .top) }
    }

    private func syncScroll(_ proxy: ScrollViewProxy, items: [PromptTimelineItem], hasServerTimeline: Bool, force: Bool = false, animated: Bool = false) {
        guard isPromptsTab, !items.isEmpty else { return }
        let newHead = items.first?.id ?? "", newTail = items.last?.id ?? "", newCount = items.count
        if hasServerTimeline {
            if force || scrolledTimelineScope != timelineScopeKey {
                scrolledTimelineScope = timelineScopeKey
                scrolledFallbackScope = timelineScopeKey
                lastTimelineHeadId = newHead; lastTimelineTailId = newTail; lastTimelineCount = newCount
                scrollToBottom(proxy, animated: animated)
                return
            }
            if !lastTimelineHeadId.isEmpty && !lastTimelineHeadId.hasPrefix("syn:") && newHead != lastTimelineHeadId && newCount > lastTimelineCount && items.contains(where: { $0.id == lastTimelineHeadId }) {
                let anchorId = lastTimelineHeadId
                lastTimelineHeadId = newHead; lastTimelineTailId = newTail; lastTimelineCount = newCount
                scrollToAnchor(proxy, id: anchorId)
                return
            }
            lastTimelineHeadId = newHead; lastTimelineTailId = newTail; lastTimelineCount = newCount
            return
        }
        if force || scrolledFallbackScope != timelineScopeKey {
            scrolledFallbackScope = timelineScopeKey
            lastTimelineHeadId = newHead; lastTimelineTailId = newTail; lastTimelineCount = newCount
            scrollToBottom(proxy, animated: animated)
        } else {
            lastTimelineHeadId = newHead; lastTimelineTailId = newTail; lastTimelineCount = newCount
        }
    }

    var body: some View {
        let serverPrompts = tl.byScope[timelineScopeKey]?.prompts ?? []
        let hasServerTimeline = !serverPrompts.isEmpty
        let items = isPromptsTab ? tl.prompts(forScope: timelineScopeKey, fallbackTasks: hasServerTimeline ? [] : fallbackTasks, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, taskId: taskId, isProjectScoped: isProjectScoped) : []
        let tailSig = "\(timelineScopeKey)|\(hasServerTimeline ? 1 : 0)|\(items.first?.id ?? "")|\(items.last?.id ?? "")|\(items.count)"
        ScrollViewReader { proxy in
            content()
                .onAppear { syncScroll(proxy, items: items, hasServerTimeline: hasServerTimeline, force: true) }
                .onChange(of: isPromptsTab) { _, nowPrompts in
                    if nowPrompts {
                        scrolledTimelineScope = ""; scrolledFallbackScope = ""
                        lastTimelineHeadId = ""; lastTimelineTailId = ""; lastTimelineCount = 0
                        syncScroll(proxy, items: items, hasServerTimeline: hasServerTimeline, force: true)
                    }
                }
                .onChange(of: timelineScopeKey) { _, _ in
                    scrolledTimelineScope = ""; scrolledFallbackScope = ""
                    lastTimelineHeadId = ""; lastTimelineTailId = ""; lastTimelineCount = 0
                    syncScroll(proxy, items: items, hasServerTimeline: hasServerTimeline, force: true)
                }
                .onChange(of: tailSig) { _, _ in
                    syncScroll(proxy, items: items, hasServerTimeline: hasServerTimeline, animated: false)
                }
                .onReceive(tl.$optimisticScrollSeq.dropFirst()) { _ in
                    guard isPromptsTab else { return }
                    lastTimelineTailId = items.last?.id ?? lastTimelineTailId
                    scrollToBottom(proxy, animated: true)
                }
        }
    }
}

extension CalmRailV5RootView {
    @ViewBuilder func projectCanvas(slug: String) -> some View {
        let canon = CalmRailModel.canonicalProjectSlug(slug, projects: s.projects)
        if CalmRailModel.isNamedProject(canon) { projectLeadCanvas(slug: canon) } else { generalProjectCanvas(canon: canon) }
    }

    func projectLeadCanvas(slug: String) -> some View {
        let lead = CalmRailModel.buildProjectLead(slug: slug, allTasks: s.allTasks, projects: s.projects, liveSubagents: s.subagents)
        return agentSessionBody(agentTitle: lead.label, projSlug: lead.slug, projLabel: lead.label, isNamedProjectLead: true, item: lead.leadAgent?.representative, sessTasks: lead.leadAgent?.tasks ?? [], sortedSubs: lead.secondarySubagents)
    }

    func generalProjectCanvas(canon: String) -> some View {
        let label = CalmRailModel.projectLabel(for: canon, projects: s.projects)
        let all = s.allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && (!$0.isBackgroundService || $0.status == "needs")
                && CalmRailModel.canonicalProjectSlug($0.project, projects: s.projects) == canon
        }.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
        let builtAll = CalmRailModel.buildProjectAgents(all, projects: s.projects, allTasks: s.allTasks, subagents: s.subagents), scopeKey = "proj:\(canon.lowercased())"
        let nsA = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects).contains { CalmRailModel.isTaskNotStarted($0, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects) } }
        let ipA = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects).contains { CalmRailModel.isTaskInProgress($0, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects) } }
        let unA = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects).contains(where: CalmRailModel.isTaskUnreadDone) }
        let dnA = builtAll.agents.filter { CalmRailModel.filterVisibleSessionTasks($0.tasks, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects).contains(where: CalmRailModel.isTaskDone) }
        let projTabs = CalmRailModel.taskFilterTabs(notStarted: nsA.count, inProgress: ipA.count, unread: unA.count, done: dnA.count, includePrompts: false)
        let eff = CalmRailModel.effectiveTaskFilter(current: projFilter, tabs: projTabs)
        let base = eff == "not_started" ? nsA : (eff == "in_progress" ? ipA : dnA)
        let q = projQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let shown = q.isEmpty ? base : base.filter { ag in
            ag.title.lowercased().contains(q) || ag.harness.lowercased().contains(q) || ag.tasks.contains { "\($0.title) \($0.displayTitle)".lowercased().contains(q) }
        }
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(label).font(Ink.subheadFont).foregroundStyle(Ink.text).lineLimit(1)
                Spacer(minLength: 8)
                rightPanelToggleButton()
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            centeredCanvas {
                HStack(spacing: 8) {
                    if !projTabs.isEmpty {
                        HStack(spacing: 4) {
                            ForEach(Array(projTabs.enumerated()), id: \.element.id) { idx, tab in
                                let isDoneTab = tab.id == "done"
                                let cnt = tab.id == "not_started" ? nsA.count : (tab.id == "in_progress" ? ipA.count : unA.count)
                                let nm = tab.id == "not_started" ? "Not started" : (tab.id == "in_progress" ? "In progress" : "Done")
                                quietFilterTab(nm, count: cnt, active: eff == tab.id, hideZero: isDoneTab, countColor: isDoneTab ? Ink.good : nil) { projFilter = tab.id; CalmRailModel.saveTaskFilter(tab.id, for: scopeKey) }.help("\(nm) (⌘\(idx + 1))")
                            }
                        }
                    }
                    Spacer()
                    FilterField(prompt: "Filter \(label)…", text: $projQuery)
                }
                if shown.isEmpty {
                    FlatHairlineList { Text(CalmRailModel.taskFilterEmptyMessage(for: eff)).font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 14) }
                } else {
                    FlatHairlineList {
                        ForEach(Array(shown.enumerated()), id: \.element.id) { idx, ag in
                            if idx > 0 { Hair() }
                            let rm = CalmRailModel.agentRowRightMeta(for: ag, now: s.now)
                            zeroSubtitleRow(isRunning: CalmRailModel.agentStatusGlyph(for: ag) == .running, title: ag.title, right: rm.text, exception: rm.isException, alert: rm.isAlert) {
                                openAgent(sessionKey: ag.id, focusTaskId: ag.representative.id)
                            }
                        }
                    }
                }
            }
        }
        .task(id: "pf-gen:\(canon):\(all.first?.id ?? 0):\(all.count)") {
            s.prefetchTopTasks(from: all, limit: 8)
        }
    }

    func agentCanvas(sessionKey: String, focusTaskId: Int) -> some View {
        let rk = s.allTasks.first(where: { $0.id == focusTaskId && !$0.isOwnerTask })?.groupKey ?? sessionKey
        let sessTasks = IdeStore.sortPanelTasks(s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && ($0.groupKey == rk || $0.groupKey == sessionKey) })
        let fb = s.allTasks.first(where: { $0.id == focusTaskId && !$0.isOwnerTask }) ?? (s.loadedTask?.id == focusTaskId && s.loadedTask?.isOwnerTask == false ? s.loadedTask : nil) ?? s.task
        let item = sessTasks.first(where: { $0.id == focusTaskId }) ?? sessTasks.first(where: { $0.countsAsWaiting }) ?? sessTasks.first(where: { $0.status == "working" }) ?? sessTasks.first ?? fb
        let slug = CalmRailModel.canonicalProjectSlug(item?.project ?? "", projects: s.projects), projLabel = CalmRailModel.projectLabel(for: slug, projects: s.projects)
        let agentTitle = CalmRailModel.stableSessionTitle(for: sessTasks, fallback: item)
        let named = CalmRailModel.isNamedProject(slug) && (CalmRailModel.projectHasFolder(slug, projects: s.projects) || !s.projects.contains { $0.slug.caseInsensitiveCompare(slug) == .orderedSame })
        return agentSessionBody(agentTitle: named ? projLabel : agentTitle, projSlug: slug, projLabel: projLabel, isNamedProjectLead: named, item: item, sessTasks: sessTasks, sortedSubs: SubagentItem.sorted(s.subagents))
    }

    func rightPanelToggleButton(ownerWaiting: Int = 0, activeSubs: Int = 0) -> some View {
        Button { if s.rightPanelOpen { s.rightPanelFullscreen = false }; s.rightPanelOpen.toggle() } label: {
            Image(systemName: "sidebar.right").font(.system(size: 14, weight: .medium)).foregroundStyle(s.rightPanelOpen ? Ink.text : Ink.muted)
                .frame(width: 32, height: 32).background(s.rightPanelOpen ? Ink.hover : Ink.card, in: RoundedRectangle(cornerRadius: 7))
                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                .overlay(alignment: .topTrailing) { if ownerWaiting > 0 { Circle().fill(Ink.honey).frame(width: 6, height: 6).offset(x: -5, y: 5) } }
        }.buttonStyle(HandPlain()).handCursor().help(s.rightPanelOpen ? "Hide right panel (⌘⌥B / ⌘\\)" : "Toggle right panel (⌘⌥B / ⌘\\)")
    }

    func agentSessionBody(agentTitle: String, projSlug slug: String, projLabel: String, isNamedProjectLead: Bool, item: TaskItem?, sessTasks: [TaskItem], sortedSubs: [SubagentItem]) -> some View {
        let activeSubs = sortedSubs.filter(\.isWorking), ownerWaitingSubs = sortedSubs.filter(\.isOwnerWaiting)
        let projItem = s.projects.first(where: { $0.slug.caseInsensitiveCompare(slug) == .orderedSame })
        let rt = CalmRailModel.sessionRuntimeStatus(for: item, tasks: sessTasks, activeSubsCount: activeSubs.count, project: projItem, vmConnected: s.vmConnected)
        let backedMap = CalmRailModel.activeSubagentTaskMap(allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects)
        let visible = CalmRailModel.filterVisibleSessionTasks(sessTasks, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, backedMap: backedMap), scopeKey = isNamedProjectLead ? "proj:\(slug.lowercased())" : "sess:\(item?.groupKey ?? "")"
        let inProgIds = CalmRailModel.inProgressTaskIds(from: visible, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, backedMap: backedMap)
        let nsT = visible.filter { !inProgIds.contains($0.id) && !CalmRailModel.isTaskDone($0) && $0.status != "dropped" }
        let ipT = visible.filter { inProgIds.contains($0.id) }
        let baseDnT = visible.filter { CalmRailModel.isTaskDone($0) }
        let olderDoneExtra: [TaskItem] = {
            guard isNamedProjectLead, !slug.isEmpty else { return [] }
            let extras = s.olderDoneTasks(for: slug)
            guard !extras.isEmpty else { return [] }
            let existingIds = Set(baseDnT.map(\.id))
            return extras.filter { !existingIds.contains($0.id) }
        }()
        let dnT = olderDoneExtra.isEmpty ? baseDnT : (baseDnT + olderDoneExtra)
        let unT = dnT.filter { !$0.isOwnerTask && CalmRailModel.isTaskUnreadDone($0) }
        let unreadCnt: Int = {
            guard isNamedProjectLead, let p = projItem else { return unT.count }
            let visIds = Set(dnT.map(\.id)), pl = CalmRailModel.projectLookup(for: s.projects), canon = CalmRailModel.canonicalProjectSlug(slug, lookup: pl)
            let hidden = s.allTasks.filter { $0.status == "done" && !$0.isOwnerTask && !$0.isSubagentTask && !visIds.contains($0.id) && CalmRailModel.canonicalProjectSlug($0.project, lookup: pl) == canon }
            return CalmRailModel.alignedProjectUnreadDoneCount(
                visibleDone: dnT.filter { !$0.isOwnerTask }.count,
                visibleUnread: unT.count,
                hiddenSiblingDone: hidden.count,
                hiddenSiblingUnread: hidden.filter { CalmRailModel.isTaskUnreadDone($0) }.count,
                serverDoneCount: p.doneCount,
                serverUnreadDoneCount: p.unreadDoneCount
            )
        }()
        let doneKey = slug.lowercased(), loadedDoneCount = dnT.filter { !$0.isOwnerTask }.count
        let serverTotalDone = max(projItem?.doneCount ?? 0, s.olderDoneTotalByProject[doneKey] ?? 0)
        let serverHasMore = s.olderDoneHasMore[doneKey], isLoadingOlderDone = s.loadingOlderDone.contains(doneKey)
        let canLoadOlderDone = isNamedProjectLead && !slug.isEmpty && (serverHasMore == true || (serverHasMore != false && serverTotalDone > loadedDoneCount))
        let remainingOlderDone = max(0, serverTotalDone - loadedDoneCount)
        let isXfer = item != nil && transferringId == item?.id
        let filterTabs = CalmRailModel.taskFilterTabs(notStarted: nsT.count, inProgress: ipT.count, unread: unT.count, done: dnT.count, includePrompts: true)
        let eff = CalmRailModel.effectiveTaskFilter(current: agentTaskFilter, tabs: filterTabs)
        let filtered = eff == "not_started" ? nsT : (eff == "in_progress" ? ipT : dnT)
        let ordered = eff == "done" ? CalmRailModel.sortDoneTasks(filtered) : filtered
        let groups = CalmRailModel.groupFollowUpThreads(ordered, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, expandedSet: expandedThreads, collapsedSet: collapsedThreads, defaultExpandAll: eff == "not_started" || eff == "in_progress", backedMap: backedMap, inProgIds: inProgIds)
        let mutedRt = isXfer ? (transferStageText.isEmpty ? "Transferring to Cloud…" : transferStageText) : (rt.location.isEmpty ? rt.label : rt.location)
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                if item == nil && isNamedProjectLead {
                    Text(projLabel).font(Ink.subheadFont).foregroundStyle(Ink.text).lineLimit(1)
                }
                HStack(spacing: 4) {
                    ForEach(Array(filterTabs.enumerated()), id: \.element.id) { idx, tab in
                        if tab.id == "prompts" {
                            quietFilterTab("Prompts", active: eff == tab.id) { agentTaskFilter = tab.id; CalmRailModel.saveTaskFilter(tab.id, for: scopeKey) }.help("Prompts (⌘\(idx + 1))")
                        } else {
                            let isDoneTab = tab.id == "done"
                            let cnt = tab.id == "not_started" ? nsT.count : (tab.id == "in_progress" ? ipT.count : unreadCnt)
                            let nm = tab.id == "not_started" ? "Not started" : (tab.id == "in_progress" ? "In progress" : "Done")
                            quietFilterTab(nm, count: cnt, active: eff == tab.id, hideZero: isDoneTab, countColor: isDoneTab ? Ink.good : nil) { agentTaskFilter = tab.id; CalmRailModel.saveTaskFilter(tab.id, for: scopeKey) }.help("\(nm) (⌘\(idx + 1))")
                        }
                    }
                }
                Spacer(minLength: 8)
                if unreadCnt >= 2 {
                    Button {
                        let ids = unT.map(\.id)
                        if isNamedProjectLead && !slug.isEmpty { s.markAllDoneTasksRead(projectSlug: slug, taskIds: ids.isEmpty ? nil : ids) }
                        else if let item, item.agentId > 0 { s.markAllDoneTasksRead(projectSlug: slug.isEmpty ? nil : slug, agentId: item.agentId, taskIds: ids.isEmpty ? nil : ids) }
                        else { s.markAllDoneTasksRead(taskIds: ids) }
                    } label: { Text("Mark all read").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 6).frame(height: 22).contentShape(Rectangle()) }
                    .buttonStyle(HandPlain()).handCursor().help("Mark all completed tasks as read")
                }
                RuntimeSubtitleButton(
                    iconName: rt.iconName, label: mutedRt, fullStatus: rt.label, isBusy: isXfer, vmConnected: s.vmConnected, item: item,
                    onMac: { if let item { s.handoffSession(taskId: item.id, target: "mac") } },
                    onCloud: { if let item { if item.isExternalSession { runTransfer(item) } else { s.handoffSession(taskId: item.id, target: "vm") } } },
                    onTransfer: { if let item { runTransfer(item) } }
                )
                rightPanelToggleButton(ownerWaiting: ownerWaitingSubs.count, activeSubs: activeSubs.count)
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if item != nil {
                let timelineScopeKey = PromptTimelineStore.scopeKey(projectSlug: isNamedProjectLead ? slug : "", taskId: item?.id)
                if eff == "prompts" {
                    SessionTimelineScrollWrapper(
                        s: s, timelineScopeKey: timelineScopeKey, isPromptsTab: true,
                        isProjectScoped: isNamedProjectLead, taskId: item?.id, fallbackTasks: sessTasks, sortedSubs: sortedSubs
                    ) {
                        centeredCanvas(anchorBottom: true) {
                            VStack(alignment: .leading, spacing: 14) {
                                if !ownerWaitingSubs.isEmpty {
                                    FlatHairlineList { waitingSubagentBanner(ownerWaitingSubs, parentTaskId: item?.id ?? 0, slug: slug) }
                                }
                                PromptTimelineView(
                                    s: s, projectSlug: isNamedProjectLead ? slug : "", taskId: item?.id, projectLabel: isNamedProjectLead ? projLabel : agentTitle,
                                    sortedSubs: sortedSubs, onOpenTask: { openTask($0) }, onOpenProject: { openProject($0) }, onOpenAgentTask: { navigateToAgent(taskId: $0) }
                                )
                            }
                        }
                    }
                    .id("prompts-scroll:\(timelineScopeKey)")
                } else {
                    centeredCanvas(anchorBottom: false) {
                        VStack(alignment: .leading, spacing: 14) {
                            let shownGroups = Array(groups.prefix(taskVisibleLimit))
                            LazyFlatHairlineList {
                                if !ownerWaitingSubs.isEmpty {
                                    waitingSubagentBanner(ownerWaitingSubs, parentTaskId: item?.id ?? 0, slug: slug)
                                    if !shownGroups.isEmpty { Hair() }
                                }
                                if groups.isEmpty && ownerWaitingSubs.isEmpty {
                                    Text(CalmRailModel.taskFilterEmptyMessage(for: eff)).font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 16)
                                }
                                ForEach(Array(shownGroups.enumerated()), id: \.element.id) { idx, grp in
                                    if idx > 0 { Hair() }
                                    CalmRailThreadGroupView(group: grp, s: s, sortedSubs: sortedSubs, keepUnreadIds: $keepUnreadIds, expandedThreads: $expandedThreads, collapsedThreads: $collapsedThreads, onOpenTask: { openTask($0) })
                                }
                                if groups.count > taskVisibleLimit {
                                    Hair()
                                    Button { taskVisibleLimit += 60 } label: {
                                        HStack { Spacer(); Text("Show more (\(groups.count - taskVisibleLimit) remaining)").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Spacer() }.frame(minHeight: 40).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor()
                                }
                                if eff == "done" && canLoadOlderDone {
                                    Hair()
                                    Button {
                                        taskVisibleLimit = max(taskVisibleLimit, groups.count + 40)
                                        s.fetchOlderDoneTasks(projectSlug: slug, currentDoneTasks: dnT)
                                    } label: {
                                        HStack(spacing: 8) {
                                            Spacer()
                                            if isLoadingOlderDone { Spinner() }
                                            Text(isLoadingOlderDone ? "Loading older completed tasks…" : (remainingOlderDone > 0 ? "Show older completed tasks (\(remainingOlderDone) more)" : "Load older completed tasks"))
                                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                            Spacer()
                                        }.frame(minHeight: 40).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor().disabled(isLoadingOlderDone)
                                }
                            }
                        }
                    }
                    .id("tasks-scroll:\(scopeKey):\(eff)")
                }
            } else if isNamedProjectLead {
                centeredCanvas {
                    FlatHairlineList {
                        HStack(spacing: 12) {
                            Text("No active session for this folder yet").font(Ink.bodyFont).foregroundStyle(Ink.faint)
                            Spacer()
                            Button("Start from Home") { openHome() }.buttonStyle(Pill())
                        }.padding(.vertical, 14)
                    }
                }
            } else {
                VStack(spacing: 10) { Spinner(); Text("Loading agent session…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: "pf-sess:\(scopeKey):\(item?.id ?? 0):\(visible.first?.id ?? 0):\(visible.count)") { s.prefetchTopTasks(from: visible, limit: 8) }
    }

    private func waitingSubagentBanner(_ subs: [SubagentItem], parentTaskId: Int, slug: String) -> some View {
        let n = subs.count, sub = subs[0], pTid = parentTaskId > 0 ? parentTaskId : sub.taskId
        return Button {
            _ = s.openSubagentTab(subId: sub.id, title: sub.name.isEmpty ? "Subagent" : sub.name, taskId: pTid, projectSlug: slug)
            if s.inspectedSubagent?.id != sub.id { s.openSubagentHistory(sub, parentTaskId: pTid) }
        } label: {
            HStack(spacing: 10) {
                Circle().fill(Ink.honey).frame(width: 6, height: 6)
                Text(n == 1 ? "1 subagent waiting for your reply" : "\(n) subagents waiting for your reply").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                Text("Open subagent").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey)
            }.padding(.horizontal, 4).frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor()
    }
}
