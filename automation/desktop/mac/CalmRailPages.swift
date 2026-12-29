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
