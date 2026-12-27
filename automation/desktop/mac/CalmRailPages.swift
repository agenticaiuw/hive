import SwiftUI
import AppKit

// Secondary canvases (home, views, add-ons, always-on agents) of the calm rail.
extension CalmRailV5RootView {
    var homeCanvas: some View {
        let live = s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !CalmRailModel.isSecondaryProjectSubagent($0, projects: s.projects) && (!$0.isBackgroundService || $0.status == "needs") && !$0.isOwnerTask }
        let waiting = live.filter { $0.status == "needs" }.sorted { $0.updated > $1.updated }
        let working = live.filter { CalmRailModel.activeAgentStatuses.contains($0.status) }.sorted { $0.updated > $1.updated }
        let shownWorking = showAllActive ? working : Array(working.prefix(8))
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
            if !waiting.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Waiting on you").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        Text("\(waiting.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.honey)
                    }
                    Card {
                        ForEach(Array(waiting.enumerated()), id: \.element.id) { idx, t in
                            if idx > 0 { Hair() }
                            let m = CalmRailModel.rowMeta(for: t, now: s.now, projectLabel: CalmRailModel.projectLabel(for: t.project, projects: s.projects))
                            zeroSubtitleRow(dot: m.isAlert ? Ink.alert : Ink.honey, title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTask(t.id) }
                        }
                    }
                }
            }
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Active tasks").font(Ink.subheadFont).foregroundStyle(Ink.text)
                    Spacer()
                    Text("\(working.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                }
                Card {
                    if shownWorking.isEmpty {
                        Text("No active agent tasks right now.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                    }
                    ForEach(Array(shownWorking.enumerated()), id: \.element.id) { idx, t in
                        if idx > 0 { Hair() }
                        let m = CalmRailModel.rowMeta(for: t, now: s.now, projectLabel: CalmRailModel.projectLabel(for: t.project, projects: s.projects))
                        zeroSubtitleRow(dot: Ink.good, title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTask(t.id) }
                    }
                }
                if working.count > 8 {
                    Button(showAllActive ? "Show fewer" : "Show \(working.count - 8) more") { showAllActive.toggle() }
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

    var newSessionCanvas: some View {
        let trimmed = newSessionDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let folderName = newSessionFolder.isEmpty ? "" : (newSessionFolder as NSString).lastPathComponent
        let canSend = !newSessionSending && !trimmed.isEmpty
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button("Home", action: openHome).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                Text("/").font(Ink.metaFont).foregroundStyle(Ink.faint)
                Text("New Session").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                Spacer()
            }.padding(.horizontal, 24).frame(height: 48)
            Hair()
            centeredCanvas {
                VStack(alignment: .leading, spacing: 6) {
                    Text("New Session").font(Ink.titleFont).foregroundStyle(Ink.text)
                    Text(newSessionFolder.isEmpty ? "Start a standalone session, or bind a folder to turn it into a Project." : "Bound to folder \(folderName). Sending will create or continue this Project.")
                        .font(Ink.bodyFont).foregroundStyle(Ink.muted)
                }
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 8) {
                        Button {
                            let panel = NSOpenPanel()
                            panel.canChooseDirectories = true
                            panel.canChooseFiles = false
                            panel.prompt = "Bind Folder"
                            if panel.runModal() == .OK, let url = panel.url {
                                newSessionFolder = url.path
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: newSessionFolder.isEmpty ? "folder.badge.plus" : "folder.fill")
                                    .font(.system(size: 12))
                                    .foregroundStyle(newSessionFolder.isEmpty ? Ink.muted : Ink.honey)
                                Text(newSessionFolder.isEmpty ? "Bind folder (turns into Project)" : folderName)
                                    .font(Ink.metaFont(.medium))
                                    .foregroundStyle(newSessionFolder.isEmpty ? Ink.text : Ink.honey)
                            }
                            .padding(.horizontal, 11).frame(height: 30)
                            .background(newSessionFolder.isEmpty ? Ink.card : Ink.honeyBg, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(newSessionFolder.isEmpty ? Ink.line : Ink.honey.opacity(0.45)))
                        }.buttonStyle(HandPlain()).handCursor().help(newSessionFolder.isEmpty ? "Choose a local folder to create a Project" : newSessionFolder)
                        if !newSessionFolder.isEmpty {
                            Button { newSessionFolder = "" } label: {
                                HStack(spacing: 4) {
                                    Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
                                    Text("Clear folder").font(Ink.metaFont(.medium))
                                }
                                .foregroundStyle(Ink.muted)
                                .padding(.horizontal, 9).frame(height: 30)
                                .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                        Spacer()
                    }
                    ZStack(alignment: .topLeading) {
                        TextEditor(text: $newSessionDraft)
                            .font(Ink.bodyFont)
                            .foregroundStyle(Ink.text)
                            .scrollContentBackground(.hidden)
                            .frame(minHeight: 120, maxHeight: 220)
                            .padding(10)
                        if newSessionDraft.isEmpty {
                            Text("What would you like this session to work on?")
                                .font(Ink.bodyFont)
                                .foregroundStyle(Ink.faint)
                                .padding(.horizontal, 15).padding(.vertical, 10)
                                .allowsHitTesting(false)
                        }
                    }
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.strong))
                    HStack {
                        Text(newSessionFolder.isEmpty ? "Standalone session" : "Project folder: \(IdeStore.displayFolderPath(newSessionFolder, slug: ""))")
                            .font(Ink.metaFont)
                            .foregroundStyle(Ink.faint)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer()
                        Button {
                            submitNewSession()
                        } label: {
                            HStack(spacing: 6) {
                                if newSessionSending { Spinner() }
                                Text(newSessionSending ? "Starting…" : (newSessionFolder.isEmpty ? "Start session" : "Start project session"))
                                    .font(Ink.bodyFont(.medium))
                            }
                            .foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .padding(.horizontal, 14).frame(height: 34)
                            .background(canSend ? Ink.honey : Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(canSend ? Color.clear : Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().disabled(!canSend)
                    }
                }
            }
        }
    }

    func submitNewSession() {
        let text = newSessionDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !newSessionSending else { return }
        newSessionSending = true
        let folder = newSessionFolder
        let slug = folder.isEmpty ? "" : (s.projects.first { $0.path == folder }?.slug ?? (folder as NSString).lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-"))
        s.selectedChat = nil
        s.direct = true
        s.attachedPath = folder
        s.runTarget = folder.isEmpty ? "all" : "local"
        s.selectedProject = slug
        Task {
            let ok = await s.send(text, files: [])
            newSessionSending = false
            if ok {
                newSessionDraft = ""
                newSessionFolder = ""
                if !slug.isEmpty {
                    sidebarSection = 0
                    openProject(slug)
                } else if let tid = s.selectedChat {
                    sidebarSection = 1
                    let key = s.allTasks.first(where: { $0.id == tid })?.groupKey ?? "t\(tid)"
                    openAgent(sessionKey: key, focusTaskId: tid)
                } else {
                    openHome()
                }
            } else {
                s.direct = false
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
                EmbeddedSingleKBView(tab: col.kbTab, version: s.lifeViewRev)
            } else {
                centeredCanvas {
                    HStack(spacing: 10) {
                        Text(col.label).font(Ink.titleFont).foregroundStyle(Ink.text)
                        Text("\(rows.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                        Spacer()
                        FilterField(prompt: "Filter \(col.label.lowercased())…", text: $viewQuery)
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
                                Button("Open Knowledge Base") { route = .view("knowledge"); if s.facts.isEmpty { s.show(.knowledge) } }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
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
            Card {
                if s.alwaysOnAgents.isEmpty { Text("No background monitors running.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14) }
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
