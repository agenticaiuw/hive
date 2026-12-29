import SwiftUI
import AppKit

// Secondary canvases (home, views, add-ons, always-on agents) of the calm rail.
extension CalmRailV5RootView {
    var homeCanvas: some View {
        let live = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !CalmRailModel.isSecondaryProjectSubagent($0, projects: s.projects) && (!$0.isBackgroundService || $0.status == "needs") && (!$0.isOwnerTask || $0.isActionableOwnerTask) }
        let waiting = live.filter { $0.countsAsWaiting }.sorted { $0.updated > $1.updated }
        let visibleLive = CalmRailModel.filterVisibleSessionTasks(live, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects)
        let working = visibleLive.filter { !$0.isOwnerTask && CalmRailModel.isTaskInProgress($0, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects) }.sorted { $0.updated > $1.updated }
        let readyToReview = CalmRailModel.homeReadyToReviewTasks(from: s.allTasks, projects: s.projects)
        let dateFmt: String = { let f = DateFormatter(); f.dateFormat = "EEEE, MMM d"; return f.string(from: Date()) }()
        return centeredCanvas {
            HStack(alignment: .firstTextBaseline) {
                Text(dateFmt).font(Ink.titleFont).foregroundStyle(Ink.text)
                Spacer()
                Text("\(waiting.count) waiting on you, \(working.count) running").font(Ink.bodyFont.monospacedDigit()).foregroundStyle(Ink.muted)
            }
            HomeComposer(s: s)
            if !waiting.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Waiting on you").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        Text("\(waiting.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.honey)
                    }
                    FlatHairlineList {
                        ForEach(Array(waiting.enumerated()), id: \.element.id) { idx, t in
                            if idx > 0 { Hair() }
                            let m = CalmRailModel.rowMeta(for: t, now: s.now, projectLabel: CalmRailModel.projectLabel(for: t.project, projects: s.projects))
                            let ownerPending = t.isActionableOwnerTask && t.status != "needs"
                            let icon: TaskStatusGlyph = ownerPending ? .waiting : TaskStatusIcon(task: t).kind
                            let right = ownerPending ? "Your turn" : m.rightText
                            zeroSubtitleRow(statusIcon: icon, title: m.title, right: right, exception: ownerPending || m.isException, alert: m.isAlert) { openTaskOrWaitingSubagent(t) }
                        }
                    }
                }
            }
            if !readyToReview.isEmpty {
                let cap = CalmRailModel.homeReadyToReviewCap
                let shownReview = showAllReview ? readyToReview : Array(readyToReview.prefix(cap))
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Text("Ready to review").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        if readyToReview.count >= 2 {
                            Button { s.markAllDoneTasksRead() } label: {
                                Text("Mark all read").font(Ink.metaFont(.medium))
                                    .foregroundStyle(Ink.muted)
                                    .padding(.horizontal, 6).frame(height: 22)
                                    .contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor().help("Mark all completed tasks as read")
                        }
                        Text("\(readyToReview.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.good)
                    }
                    FlatHairlineList {
                        ForEach(Array(shownReview.enumerated()), id: \.element.id) { idx, t in
                            if idx > 0 { Hair() }
                            let title = CalmRailModel.cleanTitle(t.title.isEmpty ? t.displayTitle : t.title)
                            let right = CalmRailModel.homeReadyToReviewRightText(for: t, now: s.now, projects: s.projects)
                            zeroSubtitleRow(statusIcon: TaskStatusIcon(task: t).kind, title: title, right: right) { openTask(t.id) }
                        }
                        if readyToReview.count > cap {
                            Hair()
                            Button { showAllReview.toggle() } label: {
                                HStack {
                                    Spacer()
                                    Text(showAllReview ? "Show fewer" : "Show all \(readyToReview.count)")
                                        .font(Ink.metaFont(.medium))
                                        .foregroundStyle(Ink.muted)
                                    Spacer()
                                }
                                .frame(minHeight: 40)
                                .contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                    }
                }
            }
        }
    }

    func viewCanvas(vid: String) -> some View {
        let views = viewsList
        let col = views.first { $0.id == vid } ?? views[0]
        let q = viewQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let rows = q.isEmpty ? col.items : col.items.filter { "\($0.title) \($0.meta) \($0.body)".lowercased().contains(q) }
        return VStack(spacing: 0) {
            HStack(spacing: 10) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        ForEach(views) { v in
                            filterPill("\(v.label) (\(v.count))", active: v.id == col.id) {
                                activeViewId = v.id
                                viewQuery = ""
                                expandedKey = nil
                                route = .view(v.id)
                                if s.facts.isEmpty { s.show(.knowledge) }
                            }
                        }
                    }
                }
                Spacer(minLength: 6)
                HStack(spacing: 4) {
                    filterPill("List", active: !showFullKB) { showFullKB = false }
                    filterPill("Full KB", active: showFullKB) { showFullKB = true }
                }.fixedSize()
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if showFullKB {
                EmbeddedSingleKBView(tab: col.kbTab, version: s.kbViewRev)
            } else {
                centeredCanvas {
                    HStack(spacing: 10) {
                        Text(col.label).font(Ink.titleFont).foregroundStyle(Ink.text)
                        Text("\(rows.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                        Spacer()
                        FilterField(prompt: "Filter \(col.label.lowercased())…", text: $viewQuery)
                    }
                    FlatHairlineList {
                        if rows.isEmpty { Text("No items yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 14) }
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

    var addonsCanvas: some View {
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
                    FlatHairlineList {
                        if list.isEmpty { Text(addonsTab == 0 ? "No installed add-ons yet." : "Loading Marketplace…").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 14) }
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

    @ViewBuilder func alwaysOnAgentCanvas(id: String) -> some View {
        let agent = s.alwaysOnAgents.first(where: { $0.id == id })
        let title = agent?.name ?? (id == "orchestrator" ? "Orchestrator" : (id == "continuous_indexer" ? "Index My Life (Continuous)" : (id == "consolidation_manager" ? "Consolidation Manager" : id)))
        let statusLbl = agent?.statusLabel ?? "Watching"
        let isPaused = agent?.status == "paused"
        let isBusy = agent?.status == "working" || agent?.status == "consolidating" || agent?.status == "indexing"
        let dotColor: Color = isPaused ? Ink.strong : (isBusy ? Ink.honey : Ink.good)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Button("Always-On") { route = .alwaysOn }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                Spacer(minLength: 8)
                HStack(spacing: 5) {
                    Circle().fill(dotColor).frame(width: 6, height: 6)
                    Text(statusLbl).font(Ink.metaFont(.medium)).foregroundStyle(isPaused ? Ink.muted : Ink.text)
                }.padding(.horizontal, 9).frame(height: 24).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                if id == "consolidation_manager" {
                    Button("Run now") {
                        s.flash("Running Consolidation Manager…")
                        Task { _ = await s.api("POST", "/api/knowledge/consolidate", body: [:]); s.refreshState() }
                    }.buttonStyle(Pill(primary: true))
                } else if id == "continuous_indexer" {
                    let isOn = agent?.enabled ?? true
                    Button(isOn ? "Pause" : "Resume") { s.setIndexLifeContinuous(!isOn) }.buttonStyle(Pill())
                    Button("Run sync") {
                        s.flash("Starting Index My Life incremental sync…")
                        Task { _ = await s.api("POST", "/api/sessions", body: ["title": "Index My Life", "node": "mac", "personal_audit": ["mode": "sync", "continuous": isOn]]); s.refreshState() }
                    }.buttonStyle(Pill(primary: true))
                }
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            if id == "orchestrator" {
                ChatHistoryDropHost(s: s, onQuote: addQuote, attach: addAttach, failed: { s.statusNote = "Couldn't read dropped picture" })
            } else {
                centeredCanvas {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title).font(Ink.titleFont).foregroundStyle(Ink.text)
                        Text(agent?.summary.isEmpty == false ? agent!.summary : (id == "consolidation_manager" ? "Consolidates knowledge, reconciles rules, and runs offline sleep-time reflection." : "Continuously keeps your Knowledge Base up to date from recent activity."))
                            .font(Ink.bodyFont).foregroundStyle(Ink.muted)
                    }
                    if id == "consolidation_manager", let a = agent {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Pending events").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text("\(a.pendingEvents)").font(Ink.subheadFont.monospacedDigit()).foregroundStyle(Ink.text)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Open decisions").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text("\(a.openDecisions)").font(Ink.subheadFont.monospacedDigit()).foregroundStyle(a.openDecisions > 0 ? Ink.honey : Ink.text)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Last run").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text(a.lastRunAt > 0 ? IdeStore.ago(s.now, a.lastRunAt) : "Not yet").font(Ink.subheadFont.monospacedDigit()).foregroundStyle(Ink.text)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                        }
                        VStack(alignment: .leading, spacing: 10) {
                            HStack {
                                Text("Recent passes").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                Button("Open Knowledge Base") { s.settingsTab = "knowledge"; showSettingsModal = true; s.show(.knowledge) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                            }
                            Card {
                                if a.history.isEmpty {
                                    Text("No consolidation passes recorded yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                                }
                                ForEach(Array(a.history.enumerated()), id: \.element.id) { idx, h in
                                    if idx > 0 { Hair() }
                                    HStack(spacing: 10) {
                                        Circle().fill(h.llmError.isEmpty ? Ink.good : Ink.alert).frame(width: 6, height: 6)
                                        Text(h.summaryText.isEmpty ? "Consolidation pass" : h.summaryText).font(Ink.bodyFont).foregroundStyle(Ink.text).frame(maxWidth: .infinity, alignment: .leading)
                                        if h.at > 0 { Text(IdeStore.ago(s.now, h.at)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                                    }.padding(.horizontal, 14).padding(.vertical, 11)
                                }
                            }
                        }
                    } else if id == "continuous_indexer", let a = agent {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Status").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text(a.enabled ? "Enabled" : "Paused").font(Ink.subheadFont).foregroundStyle(a.enabled ? Ink.good : Ink.muted)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Open gaps").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text("\(a.openGaps)").font(Ink.subheadFont.monospacedDigit()).foregroundStyle(a.openGaps > 0 ? Ink.honey : Ink.text)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                            VStack(alignment: .leading, spacing: 4) {
                                Text("Last run").font(Ink.metaFont).foregroundStyle(Ink.faint)
                                Text(a.lastRunAt > 0 ? IdeStore.ago(s.now, a.lastRunAt) : "Not yet").font(Ink.subheadFont.monospacedDigit()).foregroundStyle(Ink.text)
                            }.frame(maxWidth: .infinity, alignment: .leading).padding(14).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                        }
                        if !a.gaps.isEmpty {
                            VStack(alignment: .leading, spacing: 10) {
                                Text("Open index gaps").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Card {
                                    ForEach(Array(a.gaps.enumerated()), id: \.element.id) { idx, g in
                                        if idx > 0 { Hair() }
                                        HStack(spacing: 10) {
                                            Circle().fill(Ink.honey).frame(width: 6, height: 6)
                                            Text(g.summary.isEmpty ? g.scope : g.summary).font(Ink.bodyFont).foregroundStyle(Ink.text).frame(maxWidth: .infinity, alignment: .leading)
                                            if g.updated > 0 { Text(IdeStore.ago(s.now, g.updated)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                                        }.padding(.horizontal, 14).padding(.vertical, 11)
                                    }
                                }
                            }
                        }
                        VStack(alignment: .leading, spacing: 10) {
                            HStack {
                                Text("Recent runs").font(Ink.subheadFont).foregroundStyle(Ink.text)
                                Spacer()
                                if a.activeTaskId > 0 {
                                    Button("Inspect active run") { route = .task(a.activeTaskId) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                                }
                            }
                            Card {
                                if a.recentRuns.isEmpty {
                                    Text("No indexing runs recorded yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                                }
                                ForEach(Array(a.recentRuns.enumerated()), id: \.element.id) { idx, r in
                                    if idx > 0 { Hair() }
                                    let runDot: Color = r.status == "working" ? Ink.honey : (r.status == "done" ? Ink.good : Ink.strong)
                                    zeroSubtitleRow(dot: runDot, title: CalmRailModel.cleanTitle(r.title), right: r.updated > 0 ? IdeStore.ago(s.now, r.updated) : r.status) {
                                        if r.id > 0 { route = .task(r.id) }
                                    }
                                }
                            }
                        }
                    } else {
                        Card { Text("No additional details available for this monitor.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
                    }
                }
            }
        }
    }

    var alwaysOnCanvas: some View {
        let watchingCount = s.alwaysOnAgents.filter { $0.status != "paused" }.count
        return centeredCanvas {
            HStack {
                Text("Always-On").font(Ink.titleFont).foregroundStyle(Ink.text)
                Spacer()
                Text("\(watchingCount) watching").font(Ink.bodyFont.monospacedDigit()).foregroundStyle(Ink.muted)
            }
            FlatHairlineList {
                if s.alwaysOnAgents.isEmpty { Text("No background monitors running.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 14) }
                ForEach(Array(s.alwaysOnAgents.enumerated()), id: \.element.id) { idx, a in
                    if idx > 0 { Hair() }
                    zeroSubtitleRow(dot: a.status != "paused" ? Ink.good : Ink.strong, title: a.name, right: a.lastRunAt > 0 ? IdeStore.ago(s.now, a.lastRunAt) : a.statusLabel) {
                        openAlwaysOnAgent(a)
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
                    FlatHairlineList {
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

struct EmptyProjectComposer: View {
    @ObservedObject var s: IdeStore
    let slug: String
    let label: String
    let folder: String
    let draftKey: String
    @Binding var pendingQuote: (id: Int, text: String)?
    @Binding var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @Binding var pendingAttachments: [PendingAttachmentItem]
    var focusToken = 0
    private final class EditorRef { weak var view: ChatTextView? }
    @State private var localAttachSeq = 0
    @State private var editorRef = EditorRef()
    @State private var sentPulse = false
    @State private var imeMarked = false
    @State private var dismissedMention = ""
    @State private var composerHeight: CGFloat = 28
    @StateObject private var mentionController = ComposerMentionController()

    private var files: [URL] { s.files(for: draftKey) }
    private var currentText: String { s.draft(for: draftKey) }
    private var textBinding: Binding<String> {
        Binding(
            get: { s.draft(for: draftKey) },
            set: { next in
                guard s.draft(for: draftKey) != next else { return }
                s.saveDraft(draftKey, next)
                s.objectWillChange.send()
            }
        )
    }
    private var blank: Bool { currentText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private func queueInlineURL(_ url: URL) { localAttachSeq += 1; pendingAttachments.append(PendingAttachmentItem(id: 200_000 + localAttachSeq, url: url)) }
    private func chooseFiles() {
        let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.canChooseDirectories = true; panel.allowsMultipleSelection = true; panel.prompt = "Attach"
        panel.begin { response in
            guard response == .OK else { return }
            for url in panel.urls {
                var isDir: ObjCBool = false
                if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue { queueInlineURL(url) }
                else if let copied = try? ChatAttachments.copy(url) { queueInlineURL(copied) }
                else { queueInlineURL(url) }
            }
        }
    }
    @discardableResult private func send(_ overrideText: String? = nil) -> Bool {
        let raw = overrideText ?? editorRef.view?.encodedText ?? currentText, batch = files, parsed = Composer.extractInlineAttachments(raw)
        let uploadFiles = batch + parsed.files.filter { !batch.contains($0) }
        let composed = parsed.text
        let effectiveFolder = parsed.folder?.isEmpty == false ? parsed.folder! : folder
        guard !composed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !uploadFiles.isEmpty else { return false }
        let sendSig = "ui:project:\(slug)|\(composed)|\(uploadFiles.map(\.path).joined(separator: "\u{1F}"))"
        guard RecentSendDedup.begin(sendSig, window: 2.0) else { return false }
        let maxIdBefore = s.tasks.map(\.id).max() ?? 0
        let sendId = s.beginOptimisticSend(draftKey: draftKey, raw: raw, draftFiles: batch, text: composed, uploadFiles: uploadFiles, taskId: nil, projectSlug: slug, folder: effectiveFolder, forceNewSession: true)
        editorRef.view?.clearLiveText()
        pendingAttachments.removeAll(); pendingQuote = nil; pendingElement = nil; imeMarked = false; s.objectWillChange.send()
        let tempId = HomeComposer.beginOptimisticSession(in: s, text: composed, files: uploadFiles, folder: effectiveFolder, project: slug)
        Task {
            let ok = await s.send(composed, files: uploadFiles, draftKeyOverride: draftKey, projectOverride: slug, folderOverride: effectiveFolder, forceNewSession: true)
            RecentSendDedup.finish(sendSig, ok: ok)
            HomeComposer.finishOptimisticSession(in: s, tempId: tempId, ok: ok, maxIdBefore: maxIdBefore)
            s.finishOptimisticSend(clientMsgId: sendId, draftKey: draftKey, raw: raw, draftFiles: batch, ok: ok)
            if !ok {
                sentPulse = false
                s.objectWillChange.send()
            } else {
                sentPulse = true
                try? await Task.sleep(for: .seconds(2.2))
                sentPulse = false
            }
        }
        return true
    }

    var body: some View {
        VStack(spacing: 6) {
            ComposerMentionPopover(s: s, text: currentText, editor: editorRef.view, projectSlugOverride: slug, folderOverride: folder, controller: mentionController, dismissed: $dismissedMention)
            VStack(spacing: 4) {
                if !files.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(files, id: \.self) { url in
                                ComposerAttachmentTile(url: url) { s.removeDraftFile(url, forKey: draftKey) }
                            }
                        }
                    }
                }
                ChatEditor(text: textBinding, pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, contextKey: draftKey, minHeight: 28, maxHeight: 160, onHeightChange: { composerHeight = $0 }, onEscape: { ComposerMentionResolver.dismissIfActive(s: s, text: currentText, editor: editorRef.view, dismissed: &dismissedMention, overrideSlug: slug, overrideFolder: folder) }, onKeyDown: { mentionController.handleKeyDown($0) }, onBind: { editorRef.view = $0 }, onMarkedChange: { imeMarked = $0 }, submit: { send($0) }, attach: { _ in }, attachmentError: { s.statusNote = "Couldn't read picture" })
                    .frame(height: composerHeight)
                    .overlay(alignment: .topLeading) {
                        if currentText.isEmpty && !imeMarked {
                            Text("Message \(label) lead agent…").font(inter(15)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false)
                        }
                    }
                HStack(spacing: 10) {
                    Button(action: chooseFiles) { Image(systemName: "paperclip") }.buttonStyle(HandPlain()).help("Attach images, files, or a folder inline")
                    Spacer()
                    if sentPulse { Text("Sent ✓").font(inter(12, .semibold)).foregroundStyle(Ink.good).transition(.opacity) }
                    else if !blank { HStack(spacing: 4) { Image(systemName: "checkmark.circle").font(.system(size: 11, weight: .semibold)); Text("Draft saved").font(inter(11.5, .medium)) }.foregroundStyle(Ink.faint).help("Saved locally — safe across app restarts and updates") }
                    Button { _ = send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.honey : Ink.onHoney).frame(width: 30, height: 30).background(blank ? Ink.honey.opacity(0.28) : Ink.honey, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(blank).help("Start lead session in \(label)")
                }
            }
            .padding(.leading, 16).padding(.trailing, 9).padding(.top, 13).padding(.bottom, 9)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 22)).overlay(RoundedRectangle(cornerRadius: 22).strokeBorder(Ink.strong))
            .onDrop(of: [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item], isTargeted: nil) { ChatAttachments.attachFromItemProviders($0, attach: { queueInlineURL($0) }, failed: { s.statusNote = "Couldn't read dropped file" }) }
        }
        .frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 16).frame(maxWidth: .infinity)
        .onChange(of: draftKey) { _, _ in dismissedMention = ""; imeMarked = editorRef.view?.hasVisualText ?? !currentText.isEmpty }
        .onDisappear { if let live = editorRef.view?.encodedText, (!live.isEmpty || !DurableOutboxStore.shared.hasInFlightDraft(forKey: draftKey)) { s.saveDraft(draftKey, live) } }
    }
}
