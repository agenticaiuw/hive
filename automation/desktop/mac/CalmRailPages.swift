import SwiftUI
import AppKit

// Secondary canvases (home, add-ons) of the calm rail.
extension CalmRailV5RootView {
    var homeCanvas: some View {
        let pl = CalmRailModel.projectLookup(for: s.projects)
        let archivedSlugs = Set(pl.list.filter { $0.status.lowercased() == "archived" }.map { $0.slug.lowercased() })
        let live = s.allTasks.filter {
            $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask
                && !CalmRailModel.isSecondaryProjectSubagent($0, lookup: pl)
                && (!$0.isBackgroundService || $0.status == "needs")
                && !archivedSlugs.contains(CalmRailModel.canonicalProjectSlug($0.project, lookup: pl).lowercased())
        }
        let waiting = live.filter { $0.countsAsWaiting }.sorted { $0.updated > $1.updated }
        let homeWaitCount = CalmRailModel.homeWaitingBadgeCount(folderProjects: folderProjectsList, standaloneSessions: standaloneSessionsList)
        let visibleLive = CalmRailModel.filterVisibleSessionTasks(live, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects)
        let working = visibleLive.filter { CalmRailModel.isTaskInProgress($0, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects) }.sorted { $0.updated > $1.updated }
        let readyToReview = CalmRailModel.homeReadyToReviewTasks(from: s.allTasks, projects: s.projects)
        let dateFmt: String = { let f = DateFormatter(); f.dateFormat = "EEEE, MMM d"; return f.string(from: Date()) }()
        return centeredCanvas {
            HStack(alignment: .firstTextBaseline) {
                Text(dateFmt).font(Ink.titleFont).foregroundStyle(Ink.text)
                Spacer()
                Text("\(homeWaitCount) waiting on you, \(working.count) running").font(Ink.bodyFont.monospacedDigit()).foregroundStyle(Ink.muted)
            }
            HomeComposer(s: s)
            if !waiting.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Waiting on you").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        Text("\(homeWaitCount > 0 ? homeWaitCount : waiting.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.honey)
                    }
                    FlatHairlineList {
                        ForEach(Array(waiting.enumerated()), id: \.element.id) { idx, t in
                            if idx > 0 { Hair() }
                            let m = CalmRailModel.rowMeta(for: t, now: s.now, projectLabel: CalmRailModel.projectLabel(for: t.project, lookup: pl))
                            zeroSubtitleRow(title: m.title, right: m.rightText, exception: m.isException, alert: m.isAlert) { openTaskOrWaitingSubagent(t) }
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
                            zeroSubtitleRow(title: title, right: right) { openTask(t.id) }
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
}
