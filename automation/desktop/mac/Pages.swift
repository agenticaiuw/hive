import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Pages

// Hive: inline modeless composer at top, who needs you, who is working, ready to review, always-on, and Digest (Scheduled / Paused / Finished).
struct HomeComposer: View {
    @ObservedObject var s: IdeStore
    @State private var folder = ""; @State private var focused = false; @State private var imeMarked = false; @State private var focusToken = 0
    @State private var noQuote: (id: Int, text: String)? = nil; @State private var noElement: (id: Int, ref: WorkspaceElementRef)? = nil
    @State private var pendingAttachments: [PendingAttachmentItem] = []; @State private var attachSeq = 0; @State private var showModelPopover = false; @State private var showEffortPopover = false
    private var inlineFolder: String { Composer.extractInlineAttachments(s.input).folder ?? folder }
    private var homeDraftKey: String { inlineFolder.isEmpty ? "chat:new" : "folder:\(inlineFolder)" }
    private var files: [URL] { s.files(for: homeDraftKey) }
    private var blank: Bool { s.input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private var expanded: Bool { focused || imeMarked || !s.input.isEmpty || !files.isEmpty || !inlineFolder.isEmpty }
    private var choices: [ProviderInfo] { let r = s.providers.filter(\.signedIn); return r.isEmpty ? s.providers : r }
    private var folderSlug: String { inlineFolder.isEmpty ? "" : (s.projects.first { $0.path == inlineFolder }?.slug ?? (inlineFolder as NSString).lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")) }
    @MainActor private static var optimisticSeq = 0
    @MainActor static var linkedRealIds: [Int: Int] = [:]
    static func isOptimistic(_ id: Int) -> Bool { id <= -100_000 }
    static func optimisticTitle(_ raw: String, files: [URL] = [], project: String = "") -> String {
        let isImg: (String) -> Bool = { s in [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".tiff"].contains { s.lowercased().hasSuffix($0) } }
        var fallback: String? = nil
        let bump: (String) -> Void = { k in if fallback == nil || k == "Image attachment" { fallback = k } }
        for ln in raw.components(separatedBy: .newlines) {
            var cur = ln.trimmingCharacters(in: .whitespaces)
            if cur.isEmpty { continue }
            if cur.lowercased().hasPrefix("attachment:") { bump(isImg(cur) ? "Image attachment" : "File attachment"); continue }
            while cur.hasPrefix("["), let end = cur.firstIndex(of: "]") {
                let inner = cur[cur.index(after: cur.startIndex)..<end].trimmingCharacters(in: .whitespaces).lowercased()
                guard inner.range(of: #"^(?:attachment(?=$|[: #\d])|(?:image|file)(?:\s*\d+)?(?::|$))"#, options: .regularExpression) != nil else { break }
                bump((inner.hasPrefix("image") || isImg(inner)) ? "Image attachment" : "File attachment")
                cur = String(cur[cur.index(after: end)...]).trimmingCharacters(in: CharacterSet(charactersIn: " \t-—·:"))
            }
            if !cur.isEmpty { let f = cur.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression); return f.count <= 60 ? f : String(f.prefix(59)) + "…" }
        }
        return fallback ?? (!files.isEmpty ? (files.contains { isImg($0.lastPathComponent) } ? "Image attachment" : "File attachment") : (project.isEmpty ? "New session" : project))
    }
    @MainActor static func beginOptimisticSession(in s: IdeStore, text: String, files: [URL], folder: String, project: String) -> Int {
        optimisticSeq += 1
        let tid = -(100_000 + optimisticSeq), nowMs = Int64(Date().timeIntervalSince1970 * 1000), title = optimisticTitle(text, files: files, project: project)
        s.localSessions[tid] = IdeStore.LocalSession(TaskItem(id: tid, title: title, status: "working", project: project, need: "", updated: nowMs, sessionTitle: title, progress: files.isEmpty ? "Starting…" : "Uploading attachments…", mode: "direct"), folder: folder, provider: s.provider)
        return tid
    }
    @MainActor static func finishOptimisticSession(in s: IdeStore, tempId: Int, ok: Bool, maxIdBefore: Int) {
        guard let pending = s.localSessions[tempId] else { return }
        guard ok, !((s.selectedChat ?? 0) < 0 && s.selectedChat != tempId) else { linkedRealIds.removeValue(forKey: tempId); s.localSessions.removeValue(forKey: tempId); return }
        let sid = s.selectedChat ?? 0, realId = (sid > maxIdBefore && !linkedRealIds.values.contains(sid)) ? sid : 0
        pending.task.progress = "Starting…"; s.objectWillChange.send()
        if realId > 0 {
            linkedRealIds[tempId] = realId
            if !s.tasks.contains(where: { $0.id == realId }) && s.loadedTask?.id != realId {
                let t = pending.task
                s.loadedTask = TaskItem(id: realId, title: t.title, status: "working", project: t.project, need: "", updated: t.updated, sessionTitle: t.sessionTitle, progress: "Starting…", mode: "direct")
            }
            if s.tasks.contains(where: { $0.id == realId }) { linkedRealIds.removeValue(forKey: tempId); s.localSessions.removeValue(forKey: tempId); return }
        }
        Task { @MainActor in
            for i in 0..<40 {
                if (realId > 0 ? s.tasks.contains { $0.id == realId } : s.tasks.contains { $0.id > maxIdBefore }) || s.localSessions[tempId] == nil { break }
                if i == 1 || i == 6 { s.refreshState() }
                try? await Task.sleep(for: .milliseconds(250))
            }
            linkedRealIds.removeValue(forKey: tempId); s.localSessions.removeValue(forKey: tempId)
        }
    }
    @MainActor static func visibleSessions(_ sessions: [BoardSession]) -> [BoardSession] {
        guard !linkedRealIds.isEmpty else { return sessions }
        let realIds = Set(sessions.lazy.flatMap { $0.tasks.lazy.map(\.id) }.filter { $0 > 0 })
        return sessions.filter { linkedRealIds[$0.focus.id].map { !realIds.contains($0) } ?? true }
    }
    static func partitionPickedURLs(_ urls: [URL], isDirectory: (URL) -> Bool = { var d: ObjCBool = false; return FileManager.default.fileExists(atPath: $0.path, isDirectory: &d) && d.boolValue }) -> (folder: String?, files: [URL]) {
        var pickedFolder: String?, pickedFiles: [URL] = []
        for u in urls { if isDirectory(u) { pickedFolder = u.path } else if !pickedFiles.contains(u) { pickedFiles.append(u) } }
        return (pickedFolder, pickedFiles)
    }
    private func queueInlineURL(_ url: URL) { attachSeq += 1; pendingAttachments.append(PendingAttachmentItem(id: attachSeq, url: url)); focused = true }
    private func pickAttachments() {
        let p = NSOpenPanel(); p.canChooseFiles = true; p.canChooseDirectories = true; p.allowsMultipleSelection = true; p.prompt = "Attach"
        p.begin { response in
            guard response == .OK else { return }
            for url in p.urls {
                var isDir: ObjCBool = false
                if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue { queueInlineURL(url) }
                else { queueInlineURL((try? ChatAttachments.copy(url)) ?? url) }
            }
        }
    }
    @discardableResult
    private func submit(_ overrideText: String? = nil) -> Bool {
        let raw = overrideText ?? s.input, parsed = Composer.extractInlineAttachments(raw), batch = files, uploadFiles = batch + parsed.files.filter { !batch.contains($0) }, f = parsed.folder ?? folder
        let slug = f.isEmpty ? "" : (s.projects.first { $0.path == f }?.slug ?? (f as NSString).lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-"))
        guard !parsed.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !uploadFiles.isEmpty || !f.isEmpty else { return false }
        let composed = parsed.text, dk = f.isEmpty ? "chat:new" : "folder:\(f)", maxIdBefore = s.tasks.map(\.id).max() ?? 0
        s.selectedChat = nil; s.direct = true; s.attachedPath = f; s.runTarget = f.isEmpty ? "all" : "local"; s.selectedProject = slug
        s.suppressingDraftSave = true; s.input = ""; s.suppressingDraftSave = false
        s.clearDraftNow(dk); if dk != "chat:new" { s.clearDraftNow("chat:new") }
        s.setDraftFiles([], forKey: dk); folder = ""; focused = false; imeMarked = false
        let tempId = Self.beginOptimisticSession(in: s, text: composed, files: uploadFiles, folder: f, project: slug)
        Task {
            let ok = await s.send(composed, files: uploadFiles)
            Self.finishOptimisticSession(in: s, tempId: tempId, ok: ok, maxIdBefore: maxIdBefore)
            if !ok { s.direct = false; s.restoreFailedDraft(raw, forKey: dk); s.restoreFailedFiles(batch, forKey: dk); if s.activeDraftKey == dk { folder = f } }
        }
        return true
    }
    var body: some View {
        VStack(spacing: 6) {
            VoiceStatus(target: .composer)
            VStack(spacing: 6) {
                if !files.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(files, id: \.self) { url in
                                ComposerAttachmentTile(url: url) { s.removeDraftFile(url, forKey: homeDraftKey) }
                            }
                        }
                    }
                }
                HStack(alignment: .bottom, spacing: 8) {
                    IconButton(icon: "plus", help: "Attach images, files, or a folder inline", tap: pickAttachments)
                    VoiceMic(target: .composer)
                    ChatEditor(text: $s.input, pendingQuote: $noQuote, pendingElement: $noElement, pendingAttachments: $pendingAttachments, focusToken: focusToken, fontSize: 14.5, onMarkedChange: { imeMarked = $0 }, submit: { submit($0) }, attach: { _ in focused = true }, attachmentError: { s.statusNote = "Couldn't read picture" })
                        .frame(height: expanded ? 48 : 26)
                        .overlay(alignment: .topLeading) { if s.input.isEmpty && !imeMarked { Text("Ask or delegate anything…").font(inter(14.5)).foregroundStyle(Ink.faint).padding(.leading, 5).padding(.top, 2).allowsHitTesting(false) } }
                    Button { _ = submit() } label: { Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.faint : Ink.onHoney).frame(width: 30, height: 30).background(blank ? Ink.on : Ink.honey, in: Circle()) }.buttonStyle(HandPlain()).disabled(blank).help("Send")
                }
                if expanded && (!inlineFolder.isEmpty || s.developerMode) {
                    HStack(spacing: 8) {
                        if !inlineFolder.isEmpty { Button("Audit codebase") { s.selectedChat = nil; s.attachedPath = inlineFolder; s.selectedProject = folderSlug; s.runTarget = "local"; s.direct = true; s.page = .chat; s.loadAuditPlan() }.buttonStyle(Pill()) }
                        if s.developerMode {
                            Button { showModelPopover.toggle() } label: {
                                HStack(spacing: 4) { Image(systemName: "slider.horizontal.3").font(.system(size: 11)); Text([s.currentProvider?.label ?? (s.provider.isEmpty ? "Provider" : s.provider.capitalized), s.activeModel].filter { !$0.isEmpty }.joined(separator: " ")).font(inter(12)) }.foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 24).background(Ink.hover, in: Capsule())
                            }.buttonStyle(HandPlain()).fixedSize().handCursor()
                            .popover(isPresented: $showModelPopover, arrowEdge: .bottom) {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text("AI").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.top, 4)
                                    ForEach(choices) { p in DarkPopoverRow(title: p.label, selected: p.id == s.provider) { s.provider = p.id; showModelPopover = false } }
                                    Hair().padding(.vertical, 4)
                                    Text("Model").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10)
                                    ForEach(s.modelChoices, id: \.self) { m in DarkPopoverRow(title: Composer.modelOptionLabel(m, defaultModel: s.defaultModel), selected: m == s.activeModel) { s.model = (m == s.defaultModel ? "" : m); showModelPopover = false } }
                                }.padding(8).frame(minWidth: 220).background(Ink.card).preferredColorScheme(.dark)
                            }
                            Button { showEffortPopover.toggle() } label: {
                                HStack(spacing: 4) { Image(systemName: "gauge.medium").font(.system(size: 11)); Text(Composer.effortLabel(s.activeEffort)).font(inter(12)) }.foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 24).background(Ink.hover, in: Capsule())
                            }.buttonStyle(HandPlain()).fixedSize().handCursor()
                            .popover(isPresented: $showEffortPopover, arrowEdge: .bottom) {
                                VStack(alignment: .leading, spacing: 3) {
                                    ForEach(s.efforts(for: s.provider, model: s.activeModel), id: \.self) { eff in DarkPopoverRow(title: Composer.effortOptionLabel(eff, defaultEffort: s.defaultEffort), selected: eff == (s.activeEffort.isEmpty ? "default" : s.activeEffort)) { s.effort = (eff == s.defaultEffort ? "default" : eff); showEffortPopover = false } }
                                }.padding(8).frame(minWidth: 160).background(Ink.card).preferredColorScheme(.dark)
                            }
                        }
                        Spacer()
                    }.padding(.leading, 4)
                }
            }.padding(.horizontal, 12).padding(.vertical, 9).background(Ink.card, in: RoundedRectangle(cornerRadius: 20)).overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(expanded ? Ink.honey.opacity(0.45) : Ink.strong)).onTapGesture { focused = true; focusToken += 1 }
            .onDrop(of: [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item], isTargeted: nil) { providers in
                ChatAttachments.attachFromItemProviders(providers, attach: { queueInlineURL($0) }, failed: { s.statusNote = "Couldn't read dropped file" })
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSText.didBeginEditingNotification)) { if $0.object is ChatTextView { focused = true } }
        .onReceive(NotificationCenter.default.publisher(for: NSText.didEndEditingNotification)) { if $0.object is ChatTextView { focused = false } }
        .onReceive(NotificationCenter.default.publisher(for: .init("hive.focusComposer"))) { _ in focused = true; focusToken += 1 }
        .padding(.bottom, 6)
    }
}

struct AgentsPage: View {
    @ObservedObject var s: IdeStore
    @State private var digest = false
    @State private var hidReceiptAt: Int64 = 0
    @ObservedObject private var wake = MacWakeWordListener.shared
    @AppStorage("hive.mac.wakeword.prompted") private var wakePromptDismissed = false
    static func isScheduled(_ t: TaskItem) -> Bool {
        guard IdeStore.pending.contains(t.status) else { return false }
        return t.progress.localizedCaseInsensitiveContains("[scheduled]")
            || (t.status == "queued" && (t.progress.localizedCaseInsensitiveContains("queued on always-on") || t.progress.localizedCaseInsensitiveContains("auto-retry") || t.need.localizedCaseInsensitiveContains("auto-resum")))
    }
    static func isSessionReviewed(_ t: TaskItem) -> Bool { t.reviewedAt > 0 && t.reviewedAt >= t.updated }
    static func isReviewablePending(_ t: TaskItem) -> Bool {
        (t.status == "idle" || t.status == "open" || t.status == "waiting_on" || t.status == "queued") && !isScheduled(t)
    }
    static func homeGroups(_ sessions: [BoardSession]) -> (needs: [BoardSession], working: [BoardSession], readyToReview: [BoardSession], pinned: [BoardSession], scheduled: [BoardSession], paused: [BoardSession], archivedDone: [BoardSession]) {
        var needs: [BoardSession] = [], working: [BoardSession] = [], ready: [BoardSession] = [], pinned: [BoardSession] = [], sched: [BoardSession] = [], paused: [BoardSession] = [], done: [BoardSession] = []
        for sess in sessions {
            let t = sess.focus
            if t.status == "needs" { needs.append(sess); continue }
            if t.isBackgroundService { continue }
            if t.status == "working" { working.append(sess) }
            else if t.status == "done" {
                if !isSessionReviewed(t) { ready.append(sess) } else if sess.pinned { pinned.append(sess) } else { done.append(sess) }
            } else if IdeStore.pending.contains(t.status) {
                if isScheduled(t) { sched.append(sess) }
                else if isReviewablePending(t) && !isSessionReviewed(t) { ready.append(sess) }
                else if sess.pinned { pinned.append(sess) } else { paused.append(sess) }
            } else if sess.pinned { pinned.append(sess) }
        }
        return (needs, working, ready, pinned, sched, paused, done)
    }
    private func scheduleLabel(_ t: TaskItem) -> String {
        let p = t.progress.replacingOccurrences(of: #"^\[(?:scheduled|queued)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive]).trimmingCharacters(in: .whitespacesAndNewlines)
        if let r = "\(t.progress) \(t.need)".range(of: #"(?:in|after)\s+(\d+)\s*m"#, options: [.regularExpression, .caseInsensitive]),
           let mins = Int(String("\(t.progress) \(t.need)"[r]).filter(\.isNumber)), t.updated > 0 {
            let target = t.updated + Int64(mins) * 60_000
            if target > s.now {
                let d = Date(timeIntervalSince1970: Double(target) / 1000.0)
                let f = DateFormatter(); f.dateFormat = Calendar.current.isDateInToday(d) ? "h:mm a" : "MMM d, h:mm a"
                return "Runs \(f.string(from: d))"
            }
        }
        return p.isEmpty ? "Scheduled" : p
    }
    var body: some View {
        let g = Self.homeGroups(HomeComposer.visibleSessions(s.sessions))
        let needs = g.needs, working = g.working, readyToReview = g.readyToReview, pinnedAgents = g.pinned
        let scheduled = g.scheduled, paused = g.paused, archivedDone = g.archivedDone
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                HomeComposer(s: s)
                if !wake.enabled && !wakePromptDismissed {
                    HStack(spacing: 10) {
                        Image(systemName: "waveform").font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.honey)
                        Text("Say “Hive” hands-free to open Quick Bar from anywhere.")
                            .font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(2)
                        Spacer(minLength: 6)
                        Button("Enable “Hive”") {
                            wakePromptDismissed = true
                            wake.setEnabled(true)
                        }.buttonStyle(Pill(primary: true)).fixedSize()
                        Button("Not now") { wakePromptDismissed = true }
                            .buttonStyle(Pill()).fixedSize()
                    }
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line))
                    .padding(.top, 4)
                }
                if !s.approvals.isEmpty || !needs.isEmpty {
                    SectionLabel(text: "Ready for you")
                    ForEach(s.approvals) { ApprovalCard(a: $0, s: s) }
                    ForEach(needs) { agentRow($0.focus) }
                }
                lifePlanCard
                if !working.isEmpty {
                    SectionLabel(text: "Active Now")
                    ForEach(working) { agentRow($0.focus) }
                }
                if !readyToReview.isEmpty {
                    SectionLabel(text: "Ready to Review")
                    ForEach(readyToReview) { agentRow($0.focus, review: true) }
                }
                if !pinnedAgents.isEmpty {
                    SectionLabel(text: "Pinned Agents")
                    ForEach(pinnedAgents) { pinnedRow($0.focus) }
                }
                if !s.alwaysOnAgents.isEmpty {
                    SectionLabel(text: "Always-On Agents")
                    systemServices
                }
                if s.approvals.isEmpty && needs.isEmpty && working.isEmpty && readyToReview.isEmpty && pinnedAgents.isEmpty && s.alwaysOnAgents.isEmpty {
                    Text("No active tasks").font(inter(14)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.top, 14)
                }
                digestFooter(scheduled: scheduled, paused: paused, done: archivedDone)
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 24).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
        .overlay {
            if s.showAlwaysOnInspector {
                ModalBackdrop(onDismiss: { s.showAlwaysOnInspector = false }) {
                    VStack(spacing: 0) {
                        HStack(spacing: 10) {
                            Text("Always-On Agents").font(inter(14.5, .semibold))
                            Spacer()
                            Button("Done") { s.showAlwaysOnInspector = false }.buttonStyle(Pill())
                        }.padding(.horizontal, 16).padding(.vertical, 10).background(Ink.card)
                        Hair()
                        EmbeddedSingleKBView(tab: "agents", version: s.lifeViewRev)
                    }.frame(width: 820, height: 560).background(Ink.bg)
                }
            }
        }
        .onAppear {
            if s.selectedChat != nil || s.direct || !s.attachedPath.isEmpty {
                s.selectedChat = nil; s.direct = false; s.attachedPath = ""; s.runTarget = "all"
                s.loadActiveDraft()
            }
        }
    }

    private var systemServices: some View {
        Card {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(s.alwaysOnAgents.enumerated()), id: \.element.id) { idx, a in
                    if idx > 0 { Hair() }
                    let live = a.status != "paused"
                    let meta = [a.lastRunAt > 0 ? "Last \(IdeStore.ago(s.now, a.lastRunAt))" : "Active", a.pendingEvents > 0 ? "\(a.pendingEvents) queued" : "", a.openGaps > 0 ? "\(a.openGaps) open gap\(a.openGaps == 1 ? "" : "s")" : "", a.summary].filter { !$0.isEmpty }.joined(separator: " — ")
                    let openPrimary = {
                        if a.id == "orchestrator" { s.openOrchestrator() }
                        else if a.activeTaskId > 0 { s.open(task: a.activeTaskId) }
                        else { s.showAlwaysOnInspector = true }
                    }
                    HStack(spacing: 10) {
                        Button(action: openPrimary) {
                            HStack(spacing: 10) {
                                Circle().fill(live ? Ink.good : Ink.faint).frame(width: 7, height: 7).padding(.leading, 4)
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text(a.name).font(inter(13, .medium)).foregroundStyle(Ink.text)
                                        Tag(text: a.statusLabel, color: live ? Ink.good : Ink.muted, fill: live ? Ink.goodBg : Ink.hover).fixedSize()
                                    }
                                    Text(meta).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
                                }
                                Spacer(minLength: 6)
                                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                            }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                    }.padding(.horizontal, 12).padding(.vertical, 9)
                }
            }
        }
    }

    @ViewBuilder private var lifePlanCard: some View {
        let lp = s.lifePlanner, pending = lp.pendingItems, applied = lp.appliedItems
        let showApplied = !applied.isEmpty && lp.appliedAt > hidReceiptAt && (s.now - lp.appliedAt) < 86_400_000
        if lp.mode != "off" {
            SectionLabel(text: "Life Coach")
            Card {
                HStack(spacing: 10) {
                    Image(systemName: "calendar").font(.system(size: 13.5)).foregroundStyle(Ink.muted)
                    if lp.running {
                        Spinner()
                        Text("Updating plan…").font(inter(13)).foregroundStyle(Ink.muted)
                        Spacer()
                        Button("Open") { s.openCoach() }.buttonStyle(Pill())
                    } else if !lp.lastError.isEmpty {
                        Text("Plan update failed. Open Life Coach to retry.").font(inter(13, .medium))
                        Spacer()
                        Button("Open") { s.openCoach() }.buttonStyle(Pill())
                    } else if !pending.isEmpty {
                        let calN = pending.filter { $0.kind == "calendar" }.count, remN = pending.filter { $0.kind != "calendar" }.count
                        Button { s.openCoach("schedule") } label: {
                            HStack(spacing: 8) {
                                Text("Schedule ready (\(calN) block\(calN == 1 ? "" : "s"), \(remN) reminder\(remN == 1 ? "" : "s"))").font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                                Spacer()
                            }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                        OverflowMenuButton(help: "Life Coach options") { close in
                            DarkPopoverRow(title: "Open Life Coach", icon: "calendar") { close(); s.openCoach("schedule") }
                            DarkPopoverRow(title: "Dismiss draft", icon: "trash", destructive: true) { close(); s.dismissLifePlan() }
                        }
                    } else if showApplied {
                        let calN = applied.filter { $0.kind == "calendar" }.count, remN = applied.filter { $0.kind != "calendar" }.count
                        Button { s.openCoach("schedule") } label: {
                            HStack(spacing: 8) {
                                Text("Synced \(calN) block\(calN == 1 ? "" : "s") & \(remN) reminder\(remN == 1 ? "" : "s")").font(inter(13, .medium)).foregroundStyle(Ink.muted).lineLimit(1)
                                Spacer()
                            }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                        OverflowMenuButton(help: "Life Coach options") { close in
                            DarkPopoverRow(title: "Open Life Coach", icon: "calendar") { close(); s.openCoach("schedule") }
                            DarkPopoverRow(title: "Undo sync", icon: "arrow.uturn.backward") { close(); s.undoLifePlan() }
                            DarkPopoverRow(title: "Hide notice", icon: "eye.slash") { close(); hidReceiptAt = lp.appliedAt }
                        }
                    } else {
                        Button { s.openCoach("schedule") } label: {
                            HStack(spacing: 8) {
                                Text("Schedule & reminders").font(inter(13)).foregroundStyle(Ink.muted).lineLimit(1)
                                Spacer()
                                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                            }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                }.padding(.horizontal, 14).padding(.vertical, 10)
            }
        }
    }

    @ViewBuilder private func digestFooter(scheduled: [BoardSession], paused: [BoardSession], done: [BoardSession]) -> some View {
        let parts = [scheduled.isEmpty ? nil : "\(scheduled.count) scheduled", paused.isEmpty ? nil : "\(paused.count) paused", done.isEmpty ? nil : "\(done.count) finished"].compactMap { $0 }
        if !parts.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                Hair()
                Button { digest.toggle() } label: {
                    HStack(spacing: 12) {
                        ForEach(parts, id: \.self) { part in
                            Text(part).font(inter(12.5)).foregroundStyle(Ink.faint)
                        }
                        Spacer()
                        HStack(spacing: 5) {
                            Text("Digest").font(inter(12.5, .medium)).foregroundStyle(Ink.muted)
                            Image(systemName: digest ? "chevron.up" : "chevron.down")
                                .font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.muted)
                        }
                    }.padding(.vertical, 12).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor()
                if digest {
                    if !scheduled.isEmpty { SectionLabel(text: "Scheduled"); ForEach(scheduled) { digestRow($0.focus, kind: "scheduled") } }
                    if !paused.isEmpty { SectionLabel(text: "Paused"); ForEach(paused) { digestRow($0.focus, kind: "paused") } }
                    if !done.isEmpty { SectionLabel(text: "Finished"); ForEach(done) { digestRow($0.focus, kind: "done") } }
                }
            }.padding(.top, 24)
        }
    }

    private func digestRow(_ t: TaskItem, kind: String) -> some View {
        let sched = kind == "scheduled", paused = kind == "paused", upNext = t.status == "waiting_on"
        let canRestore = kind == "done" || (paused && Self.isReviewablePending(t) && Self.isSessionReviewed(t))
        let unmetDeps = upNext ? t.dependsOn.compactMap { did in s.tasks.first(where: { $0.id == did && $0.status != "done" })?.title } : []
        let upNextPreview = unmetDeps.isEmpty ? t.progress : "Up next · after \(unmetDeps.joined(separator: ", "))"
        let preview = sched ? scheduleLabel(t) : (upNext ? upNextPreview : ([t.outcome, paused ? t.need : "", paused ? t.progress : ""].first { !$0.isEmpty } ?? ""))
        return HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 7) {
                        SessionBadge(tag: s.sessionTag(for: t), size: 13).fixedSize()
                        Text(t.displayTitle).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                        if sched { Tag(text: scheduleLabel(t), color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                        else if upNext { Tag(text: "Up next", color: Ink.muted, fill: Ink.hover).fixedSize() }
                        Spacer(minLength: 6)
                        OriginBadge(task: t).fixedSize()
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                    }
                    if !sched && !preview.isEmpty { Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
                }.padding(.vertical, 6).frame(minHeight: 36).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(preview.isEmpty ? t.displayTitle : preview)
            OverflowMenuButton(help: "Session actions") { close in
                if canRestore { DarkPopoverRow(title: "Return to review", icon: "arrow.uturn.backward") { close(); s.restoreReview(t) } }
                if sched || paused {
                    DarkPopoverRow(title: sched ? "Run now" : "Resume", icon: "play") { close(); s.resumeTask(t.id) }
                    DarkPopoverRow(title: "Mark done", icon: "checkmark.circle") { close(); s.settleTask(t.id) }
                }
                DarkPopoverRow(title: "Change folder…", icon: "folder") { close(); s.rebindSessionFolder(t) }
                DarkPopoverRow(title: t.pinned ? "Unpin from Home" : "Pin to Home", icon: t.pinned ? "pin.slash" : "pin") { close(); s.setPinned(t, pinned: !t.pinned) }
                DarkPopoverRow(title: "Stage in Life Coach", icon: "calendar.badge.plus") { close(); s.stageThoughtToCoach(t) }
                if t.status != "dropped" {
                    Hair().padding(.vertical, 2)
                    DarkPopoverRow(title: "Retire session…", icon: "archivebox", destructive: true) { close(); s.retireTask(t.id, title: t.displayTitle) }
                }
            }
        }.padding(.horizontal, 10).contextMenu {
            if canRestore { Button("Return to review") { s.restoreReview(t) } }
            if sched || paused { Button(sched ? "Run now" : "Resume") { s.resumeTask(t.id) }; Button("Mark done") { s.settleTask(t.id) } }
            Button("Change folder…", systemImage: "folder") { s.rebindSessionFolder(t) }
            Button(t.pinned ? "Unpin from Home" : "Pin to Home", systemImage: t.pinned ? "pin.slash" : "pin") { s.setPinned(t, pinned: !t.pinned) }
            Button("Stage in Life Coach", systemImage: "calendar.badge.plus") { s.stageThoughtToCoach(t) }
            if t.status != "dropped" { Divider(); Button("Retire", role: .destructive) { s.retireTask(t.id, title: t.displayTitle) } }
        }
    }

    private func pinnedRow(_ t: TaskItem) -> some View {
        HStack(spacing: 10) {
            Button { s.open(task: t.id) } label: {
                HStack(spacing: 7) {
                    Image(systemName: "pin.fill").font(.system(size: 10.5)).foregroundStyle(Ink.honey)
                    SessionBadge(tag: s.sessionTag(for: t), size: 13.5).fixedSize()
                    Text(t.displayTitle).font(inter(13.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                    if t.status == "waiting_on" { Tag(text: "Up next", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    Spacer(minLength: 6)
                    OriginBadge(task: t).fixedSize()
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(12)).foregroundStyle(Ink.faint).fixedSize()
                }.padding(.leading, 14).padding(.trailing, 4).padding(.vertical, 10).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help("Open reusable agent")
            OverflowMenuButton(help: "Pinned agent actions") { close in
                DarkPopoverRow(title: "Open", icon: "arrow.up.right") { close(); s.open(task: t.id) }
                DarkPopoverRow(title: "Change folder…", icon: "folder") { close(); s.rebindSessionFolder(t) }
                DarkPopoverRow(title: "Stage in Life Coach", icon: "calendar.badge.plus") { close(); s.stageThoughtToCoach(t) }
                Hair().padding(.vertical, 2); DarkPopoverRow(title: "Unpin from Home", icon: "pin.slash") { close(); s.setPinned(t, pinned: false) }
                if t.status != "dropped" {
                    DarkPopoverRow(title: "Retire session…", icon: "archivebox", destructive: true) { close(); s.retireTask(t.id, title: t.displayTitle) }
                }
            }.padding(.trailing, 8)
        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line).allowsHitTesting(false))
        .contextMenu {
            Button("Change folder…", systemImage: "folder") { s.rebindSessionFolder(t) }
            Button("Unpin from Home", systemImage: "pin.slash") { s.setPinned(t, pinned: false) }; Button("Stage in Life Coach", systemImage: "calendar.badge.plus") { s.stageThoughtToCoach(t) }
            if t.status != "dropped" { Divider(); Button("Retire", role: .destructive) { s.retireTask(t.id, title: t.displayTitle) } }
        }
    }

    static func homeRowContent(for t: TaskItem) -> (heading: String, detail: String) {
        let heading = t.displayTitle
        let clean: (String) -> String = {
            $0.replacingOccurrences(of: #"^\[blocked\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive])
                .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if t.status == "needs" {
            let sub = [t.question, t.need, t.why].map(clean).first { !$0.isEmpty } ?? ""
            return (heading, sub.caseInsensitiveCompare(heading) == .orderedSame ? "" : sub)
        }
        let detail = [t.status == "working" ? t.progress : t.outcome, t.progress, t.lastLog, t.title].map(clean)
            .first { !$0.isEmpty && $0 != heading && !$0.hasPrefix(heading) } ?? ""
        return (heading, detail)
    }

    private func agentRow(_ t: TaskItem, review: Bool = false) -> some View {
        let needs = t.status == "needs", upNext = t.status == "waiting_on"
        let row = Self.homeRowContent(for: t), heading = row.heading, context = row.detail
        let count = s.children(of: t).count
        return HStack(spacing: 10) {
            Button { if let rid = HomeComposer.linkedRealIds[t.id] { s.open(task: rid) } else if !HomeComposer.isOptimistic(t.id) { s.open(task: t.id) } } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        if t.status == "working" { Spinner() }
                        if needs { Circle().fill(Ink.honey).frame(width: 6, height: 6) }
                        if upNext { Image(systemName: "clock").font(.system(size: 11)).foregroundStyle(Ink.muted) }
                        SessionBadge(tag: s.sessionTag(for: t), size: 13.5).fixedSize()
                        Text(heading).font(inter(13.5, .semibold)).foregroundStyle(Ink.text)
                            .lineLimit(2).fixedSize(horizontal: false, vertical: true)
                        if upNext { Tag(text: "Up next", color: Ink.muted, fill: Ink.hover).fixedSize() }
                        Spacer(minLength: 6)
                        if count > 0 { Text(count == 1 ? "1 subagent" : "\(count) subagents").font(inter(12)).foregroundStyle(Ink.muted).fixedSize() }
                        OriginBadge(task: t).fixedSize()
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(12)).foregroundStyle(Ink.muted).fixedSize()
                    }
                    if !context.isEmpty && context != heading {
                        Text(context).font(inter(12.5)).foregroundStyle(Ink.muted)
                            .lineLimit(needs ? 2 : 1).fixedSize(horizontal: false, vertical: true)
                            .padding(.leading, needs ? 13 : 0)
                    }
                }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 14).padding(.trailing, review ? 0 : 14).padding(.vertical, 12).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(review && t.status == "done" ? "Review in Workspace" : "Open Workspace")
            if review {
                Button(t.status == "done" ? "Review ›" : "Open ›") { s.open(task: t.id) }.buttonStyle(Pill()).padding(.trailing, 12)
            }
        }.background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line).allowsHitTesting(false))
        .contextMenu {
            if !HomeComposer.isOptimistic(t.id) {
                if review { Button("Mark reviewed", systemImage: "checkmark") { s.setTaskReviewed(t, reviewed: true) } }
                Button("Change folder…", systemImage: "folder") { s.rebindSessionFolder(t) }
                Button(t.pinned ? "Unpin from Home" : "Pin to Home", systemImage: t.pinned ? "pin.slash" : "pin") { s.setPinned(t, pinned: !t.pinned) }
                Button("Stage in Life Coach", systemImage: "calendar.badge.plus") { s.stageThoughtToCoach(t) }
                if t.status != "dropped" { Divider(); Button("Retire", role: .destructive) { s.retireTask(t.id, title: t.displayTitle) } }
            }
        }
    }
}
struct CoachPage: View {
    @ObservedObject var s: IdeStore
    @State private var loading = true; @State private var failed = false; @State private var attempt = 0
    @State private var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State private var pendingAttachments: [PendingAttachmentItem] = []; @State private var attachSeq = 0
    private static let dropTypes: [UTType] = [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item]
    private func addAttachment(_ url: URL) { attachSeq += 1; pendingAttachments.append(PendingAttachmentItem(id: attachSeq, url: url)); s.coachComposerFocusToken += 1 }
    private func quoteCoach(_ q: String) { let t = q.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; s.coachComposerFocusToken += 1; s.coachPendingQuote = (id: s.coachComposerFocusToken, text: t) }
    static func normalizeCoachUserMessage(_ raw: String) -> String {
        let isTok: (String) -> Bool = { $0.hasPrefix("[Image ") || $0.hasPrefix("[File: ") || $0.hasPrefix("Attachment: ") }
        var out: [String] = [], prevQ = false, prevTok = false
        for line in raw.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n") {
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.isEmpty { if out.last != "" { out.append("") }; prevQ = false; prevTok = false; continue }
            let q = t == ">" || t.hasPrefix("> "), tok = isTok(t)
            if !out.isEmpty && out.last != "" && ((q != prevQ) || tok || prevTok) { out.append("") }
            out.append(line); prevQ = q; prevTok = tok
        }
        return out.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }
    static func coachLogEntries(_ thread: [CoachTurnEntry]) -> [ChatEntry] {
        let ordered = thread.enumerated().sorted { $0.element.at != $1.element.at ? $0.element.at < $1.element.at : $0.offset > $1.offset }.map(\.element)
        var out: [ChatEntry] = []
        for (i, turn) in ordered.enumerated() {
            if !turn.user.isEmpty { out.append(ChatEntry(id: i * 2 + 1, who: "owner", text: normalizeCoachUserMessage(turn.user), at: turn.at)) }
            if !turn.coach.isEmpty { out.append(ChatEntry(id: i * 2 + 2, who: "agent", text: turn.coach, at: turn.at)) }
        }
        return out
    }
    var body: some View {
        VStack(spacing: 0) {
            if s.coachTab == .activity {
                let entries = Self.coachLogEntries(s.lifePlanner.thread)
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 16) {
                            ForEach(entries) { e in MessageView(e: e, source: "Life Coach", openTask: { s.open(task: $0) }, quoteText: quoteCoach).equatable().id(e.id) }
                            if s.lifePlanner.running { HStack(spacing: 8) { Spinner(); Text("Updating plan…").font(inter(12.5)).foregroundStyle(Ink.muted) }.padding(.vertical, 3) }
                            Color.clear.frame(height: 1).id("end")
                        }.frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 14).frame(maxWidth: .infinity)
                    }.defaultScrollAnchor(.bottom)
                    .onAppear { DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
                    .onChange(of: entries.last?.id) { _, _ in DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
                    .onChange(of: s.lifePlanner.running) { _, _ in DispatchQueue.main.async { proxy.scrollTo("end", anchor: .bottom) } }
                }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
                .overlay { if entries.isEmpty && !s.lifePlanner.running { VStack(spacing: 10) { Logo(size: 52); Text("No Life Coach messages yet.").font(inter(13)).foregroundStyle(Ink.faint) } } }
            } else {
                ZStack {
                    TaskDashboard(id: 0, version: s.lifeViewRev, loading: $loading, plannerFailed: { failed = true }).id(attempt)
                    if failed { VStack(spacing: 10) { Text("Schedule unavailable").foregroundStyle(Ink.muted); Button("Retry") { failed = false; loading = true; attempt += 1 }.buttonStyle(Pill()) }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg) }
                    else if loading { Spinner() }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            Composer(s: s, files: s.filesBinding(for: "coach:main"), pendingQuote: $s.coachPendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: s.coachComposerFocusToken, fullWidth: s.coachTab != .activity)
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
        .onDrop(of: Self.dropTypes, isTargeted: nil) { ChatAttachments.attachFromItemProviders($0, attach: addAttachment, failed: { s.statusNote = "Couldn't read dropped file" }) }
    }
}
struct EmbeddedSingleKBView: View {
    let tab: String
    let version: Int64
    @State private var loading = false
    @State private var failed = ""
    @State private var attempt = 0
    var body: some View {
        ZStack {
            TaskDashboard(id: -1, version: version, customPath: "/api/knowledge/view?tab=\(tab)&chrome=single", loading: $loading, onFailed: { failed = $0 }).id("\(tab)-\(attempt)")
            if !failed.isEmpty {
                VStack(spacing: 10) {
                    Text("Couldn’t load view").font(inter(14, .semibold))
                    Text(failed).font(inter(12)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 380)
                    Button("Retry") { failed = ""; loading = true; attempt += 1 }.buttonStyle(Pill(primary: true))
                }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
            } else if loading { Spinner() }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct KnowledgePage: View {
    @ObservedObject var s: IdeStore
    @State private var learnFocus = ""
    @State private var learnExclude: Set<String> = []
    @State private var learnProvider = ""
    @State private var learnModel = ""
    @State private var learnEffort = "xhigh"
    @State private var showLearnModelPop = false
    @State private var showLearnEffortPop = false
    private var learnReadyProviders: [ProviderInfo] { let r = s.providers.filter(\.signedIn); return r.isEmpty ? s.providers : r }
    private var activeLearnProvider: String {
        if !learnProvider.isEmpty { return learnProvider }
        return s.providers.first { $0.isDefault && $0.signedIn }?.id ?? learnReadyProviders.first?.id ?? s.provider
    }
    private var activeLearnModel: String {
        if !learnModel.isEmpty { return learnModel }
        return s.providers.first { $0.id == activeLearnProvider }?.defaultModel ?? s.models[activeLearnProvider]?.first ?? ""
    }
    private static let learnExclusions: [(id: String, title: String)] = [
        ("photos", "Photos"), ("finances", "Finances"), ("messages", "Private messages"), ("public_web", "Public web"),
    ]
    @State private var lifeLoading = false
    @State private var kbFailed = ""
    @State private var kbAttempt = 0
    var body: some View {
        VStack(spacing: 0) {
            if s.showIndexLife {
                let syncOn = s.knowledgeHealth?.indexLifeEnabled ?? true
                Card {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text("Index My Life").font(inter(15, .semibold))
                            Spacer()
                            Button { s.setIndexLifeContinuous(!syncOn) } label: {
                                HStack(spacing: 5) {
                                    Circle().fill(syncOn ? Ink.good : Ink.faint).frame(width: 6, height: 6)
                                    Text(syncOn ? "Continuous sync: On" : "Continuous sync: Off").font(inter(11.5, .medium)).foregroundStyle(syncOn ? Ink.text : Ink.muted)
                                }.padding(.horizontal, 9).frame(height: 24).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(syncOn ? Ink.good.opacity(0.45) : Ink.line))
                            }.buttonStyle(HandPlain()).handCursor()
                            Button { s.showIndexLife = false } label: { Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(Ink.muted) }.buttonStyle(HandPlain())
                        }
                        HStack(spacing: 6) {
                            Text("Exclude:").font(inter(12)).foregroundStyle(Ink.faint)
                            ForEach(Self.learnExclusions, id: \.id) { ex in
                                let off = learnExclude.contains(ex.id)
                                Button { if off { learnExclude.remove(ex.id) } else { learnExclude.insert(ex.id) } } label: {
                                    Text(ex.title).strikethrough(off).font(inter(12, off ? .semibold : .medium))
                                        .foregroundStyle(off ? Ink.alert : Ink.muted)
                                        .padding(.horizontal, 9).frame(height: 24)
                                        .background(off ? Ink.alertBg : Ink.bg, in: Capsule())
                                        .overlay(Capsule().strokeBorder(off ? Ink.alert.opacity(0.45) : Ink.line))
                                }.buttonStyle(HandPlain())
                            }
                        }
                        TextField("Focus or extra exclusions…", text: $learnFocus)
                            .textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                            .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        Text("Read-only. Account numbers, card numbers, and secrets are never stored.")
                            .font(inter(11.5)).foregroundStyle(Ink.muted)
                        HStack(spacing: 8) {
                            let pInfo = s.providers.first { $0.id == activeLearnProvider }
                            let mList = s.models[activeLearnProvider] ?? (activeLearnModel.isEmpty ? [] : [activeLearnModel])
                            let effList = s.efforts(for: activeLearnProvider, model: activeLearnModel)
                            let curEff = effList.contains(learnEffort) ? learnEffort : (effList.last ?? learnEffort)
                            Button("Start indexing") {
                                s.showIndexLife = false; let f = learnFocus; learnFocus = ""
                                s.startPersonalAudit(exclude: Array(learnExclude).sorted(), focus: f, continuous: syncOn, provider: activeLearnProvider, model: activeLearnModel, effort: curEff)
                            }.buttonStyle(Pill(primary: true))
                            if s.developerMode {
                                Button { showLearnModelPop.toggle() } label: {
                                    HStack(spacing: 5) { Image(systemName: "slider.horizontal.3").font(.system(size: 11.5)); Text([pInfo?.label ?? activeLearnProvider.capitalized, activeLearnModel].filter { !$0.isEmpty }.joined(separator: " ")).font(inter(12)) }
                                        .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                                }.buttonStyle(HandPlain()).fixedSize().handCursor()
                                .popover(isPresented: $showLearnModelPop, arrowEdge: .bottom) {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text("AI").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.top, 4)
                                        ForEach(learnReadyProviders) { p in DarkPopoverRow(title: p.label, selected: p.id == activeLearnProvider) { learnProvider = p.id; learnModel = ""; showLearnModelPop = false } }
                                        Hair().padding(.vertical, 4)
                                        Text("Model").font(inter(11, .semibold)).foregroundStyle(Ink.faint).padding(.horizontal, 10)
                                        ForEach(mList, id: \.self) { m in DarkPopoverRow(title: m, selected: m == activeLearnModel) { learnModel = m; showLearnModelPop = false } }
                                    }.padding(8).frame(minWidth: 220).background(Ink.card).preferredColorScheme(.dark)
                                }
                                Button { showLearnEffortPop.toggle() } label: {
                                    HStack(spacing: 4) { Image(systemName: "gauge.medium").font(.system(size: 11.5)); Text(Composer.effortLabel(curEff)).font(inter(12)) }
                                        .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                                }.buttonStyle(HandPlain()).fixedSize().handCursor()
                                .popover(isPresented: $showLearnEffortPop, arrowEdge: .bottom) {
                                    VStack(alignment: .leading, spacing: 3) {
                                        ForEach(effList, id: \.self) { eff in DarkPopoverRow(title: Composer.effortLabel(eff), selected: eff == curEff) { learnEffort = eff; showLearnEffortPop = false } }
                                    }.padding(8).frame(minWidth: 160).background(Ink.card).preferredColorScheme(.dark)
                                }
                            }
                            Button("Close") { s.showIndexLife = false }.buttonStyle(Pill())
                        }
                    }.padding(14)
                }.padding(.horizontal, 18).padding(.top, 10)
            }
            ZStack {
                TaskDashboard(id: -1, version: s.lifeViewRev, loading: $lifeLoading, onFailed: { kbFailed = $0 }).id(kbAttempt)
                if !kbFailed.isEmpty {
                    VStack(spacing: 12) {
                        Text("Couldn’t load Knowledge Base").font(inter(15, .semibold)).foregroundStyle(Ink.text)
                        Text(kbFailed).font(inter(12.5)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
                        Button("Retry") { kbFailed = ""; lifeLoading = true; kbAttempt += 1 }.buttonStyle(Pill(primary: true))
                    }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
                } else if lifeLoading { Spinner() }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

// Unified Apps hub: Your Apps (installed, custom & browser site extensions) + Discover (built-in & marketplace).
struct AppsPage: View {
    @ObservedObject var s: IdeStore
    @State private var tab = 0; @State private var query = ""; @State private var selected: AppItem? = nil; @State private var selectedMod: RuleItem? = nil
    @State private var showGenMacApp = false; @State private var genName = ""; @State private var genSummary = ""; @State private var genTemplate = "utility"
    @State private var genBusy = false; @State private var genStatus = ""; @State private var genError = false
    private var browserMods: [RuleItem] { s.rules.filter(\.isExtension) }
    private func note(_ text: String) -> some View { Text(text).font(inter(13.5)).foregroundStyle(Ink.faint).padding(.horizontal, 14).frame(height: 52) }
    static func appIcon(for slug: String) -> String {
        switch slug.lowercased() {
        case "life-coach": return "calendar"
        case "index-my-life": return "sparkles"
        case "hive-call": return "video"
        case "media-studio": return "photo.on.rectangle.angled"
        case "mac-screen-recorder-audio": return "record.circle"
        case "media-trim-studio": return "scissors"
        case "web-highlighter": return "highlighter"
        default: return "macwindow"
        }
    }
    private func seg(_ title: String, _ count: Int, _ idx: Int) -> some View {
        Button { tab = idx } label: {
            HStack(spacing: 5) {
                Text(title).font(inter(12.5, tab == idx ? .semibold : .medium)).foregroundStyle(tab == idx ? Ink.text : Ink.muted)
                if count > 0 { Text("\(count)").font(inter(11)).foregroundStyle(Ink.faint) }
            }.padding(.horizontal, 10).frame(height: 26).background(tab == idx ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
    private func appRow(_ a: AppItem, onTap: @escaping () -> Void, @ViewBuilder trailing: () -> some View) -> some View {
        HStack(alignment: .center, spacing: 12) {
            Button(action: onTap) {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: Self.appIcon(for: a.slug)).font(.system(size: 15, weight: .medium)).foregroundStyle(Ink.honey)
                        .frame(width: 32, height: 32).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 3) {
                        Text(a.name).font(inter(14, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                        if !a.description.isEmpty { Text(a.description).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading) }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            trailing()
        }.padding(.horizontal, 14).padding(.vertical, 11)
    }
    private func modRow(_ r: RuleItem) -> some View {
        HStack(alignment: .center, spacing: 12) {
            Button { selectedMod = r } label: {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: "puzzlepiece.extension").font(.system(size: 15, weight: .medium)).foregroundStyle(Ink.honey)
                        .frame(width: 32, height: 32).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 6) {
                            Text(r.scope.isEmpty ? "Site Extension" : IdeStore.scopeName(r.scope)).font(inter(14, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                            Tag(text: "Site Extension", color: Ink.muted, fill: Ink.hover).fixedSize()
                        }
                        Text(r.text).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(1)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            OverflowMenuButton(help: "Site extension actions") { close in
                DarkPopoverRow(title: "Inspect details", icon: "info.circle") { close(); selectedMod = r }
                Hair().padding(.vertical, 2)
                DarkPopoverRow(title: "Remove extension", icon: "trash", destructive: true) { close(); s.deleteRule(r.id) }
            }
        }.padding(.horizontal, 14).padding(.vertical, 11)
        .contextMenu {
            Button("Inspect details", systemImage: "info.circle") { selectedMod = r }
            Divider()
            Button("Remove extension", role: .destructive) { s.deleteRule(r.id) }
        }
    }
    @State private var appLoading = false; @State private var appError = ""; @State private var appReload: Int64 = 1
    var body: some View {
        if let slug = s.activeAppSlug {
            let app = s.apps.first(where: { $0.slug == slug })
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Button { s.activeAppSlug = nil; appError = "" } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                            Text("Apps").font(inter(13, .medium))
                        }
                    }.buttonStyle(Pill())
                    Text(app?.name ?? slug).font(inter(14, .semibold)).lineLimit(1)
                    Spacer()
                    OverflowMenuButton(help: "App options") { close in
                        DarkPopoverRow(title: "Open in Browser ↗", icon: "arrow.up.right.square") { close(); s.openAppInBrowser(slug) }
                        if app?.tweakable == true {
                            DarkPopoverRow(title: "Customize with Agent", icon: "wand.and.stars") { close(); s.activeAppSlug = nil; s.tweakApp(slug) }
                        }
                        DarkPopoverRow(title: "Share / Export…", icon: "square.and.arrow.up") { close(); s.exportApp(slug) }
                    }
                }.padding(.horizontal, 16).padding(.vertical, 10)
                Hair()
                TaskDashboard(id: -3, version: appReload, customPath: "/app/\(slug)", loading: $appLoading, onFailed: { appError = $0 })
                    .id(slug).onChange(of: slug) { _, _ in appError = "" }
                    .frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
                    .overlay {
                        if !appError.isEmpty {
                            VStack(spacing: 10) {
                                Text("Couldn’t load \(app?.name ?? slug)").font(inter(14, .semibold)).foregroundStyle(Ink.text)
                                Text(appError).font(inter(12.5)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
                                HStack(spacing: 8) {
                                    Button("Retry") { appError = ""; appReload += 1 }.buttonStyle(Pill(primary: true))
                                    Button("Open in Browser ↗") { s.openAppInBrowser(slug) }.buttonStyle(Pill())
                                }
                            }.padding(24)
                        } else if appLoading { Spinner() }
                    }
            }
        } else {
        PageColumn(maxWidth: 920) {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    seg("Your Apps", s.apps.count + browserMods.count, 0)
                    seg("Discover", (s.market ?? []).count, 1)
                }.padding(3).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                Spacer()
                if tab == 1 {
                    FilterField(prompt: "Search apps & extensions…", text: $query).frame(width: 240)
                } else {
                    Button("+ New Mac App") { genStatus = ""; genError = false; showGenMacApp = true }.buttonStyle(Pill())
                }
            }.padding(.vertical, 8)
            if tab == 0 {
                Card {
                    if s.apps.isEmpty && browserMods.isEmpty { note("No apps yet. Explore Discover to install one.") }
                    ForEach(Array(s.apps.enumerated()), id: \.element.id) { i, a in
                        if i > 0 { Hair() }
                        appRow(a, onTap: { s.openApp(a.slug) }) {
                            OverflowMenuButton(help: "Actions for \(a.name)") { close in
                                DarkPopoverRow(title: "Open", icon: "arrow.up.right") { close(); s.openApp(a.slug) }
                                DarkPopoverRow(title: "Open in Browser ↗", icon: "safari") { close(); s.openAppInBrowser(a.slug) }
                                if a.tweakable {
                                    DarkPopoverRow(title: "Customize with Agent", icon: "wand.and.stars") { close(); s.tweakApp(a.slug) }
                                }
                                DarkPopoverRow(title: "Share / Export…", icon: "square.and.arrow.up") { close(); s.exportApp(a.slug) }
                                DarkPopoverRow(title: "Details", icon: "info.circle") { close(); selected = a }
                                Hair().padding(.vertical, 2)
                                DarkPopoverRow(title: "Remove", icon: "trash", destructive: true) { close(); s.deleteApp(a.slug) }
                            }
                        }
                        .contextMenu {
                            Button("Open") { s.openApp(a.slug) }
                            Button("Open in Browser ↗") { s.openAppInBrowser(a.slug) }
                            if a.tweakable { Button("Customize with Agent") { s.tweakApp(a.slug) } }
                            Button("Share / Export…") { s.exportApp(a.slug) }
                            Divider()
                            Button("Remove", role: .destructive) { s.deleteApp(a.slug) }
                        }
                    }
                    ForEach(Array(browserMods.enumerated()), id: \.element.id) { i, r in
                        if !s.apps.isEmpty || i > 0 { Hair() }
                        modRow(r)
                    }
                }
            } else {
                Card {
                    let found = s.market ?? []
                    if found.isEmpty { note(s.market == nil ? "Looking…" : "Nothing matches yet.") }
                    ForEach(Array(found.enumerated()), id: \.element.id) { i, a in
                        if i > 0 { Hair() }
                        let installed = s.apps.contains(where: { $0.slug == a.slug })
                        appRow(a, onTap: { selected = a }) {
                            if a.votes > 0 { Text("▲ \(a.votes)").font(inter(12)).foregroundStyle(Ink.faint) }
                            if installed { Tag(text: "Installed", color: Ink.good, fill: Ink.goodBg) }
                            else { Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill()) }
                        }
                    }
                }
            }
        }
        .task(id: query) {
            try? await Task.sleep(for: .milliseconds(query.isEmpty ? 0 : 250))
            if !Task.isCancelled { s.searchMarket(query) }
        }
        .overlay {
            if showGenMacApp {
                ModalBackdrop(onDismiss: { showGenMacApp = false }) {
                    VStack(alignment: .leading, spacing: 14) {
                        HStack {
                            Text("Generate Native Mac App").font(inter(16, .semibold))
                            Spacer()
                            Button("Done") { showGenMacApp = false }.buttonStyle(Pill())
                        }
                        Field(prompt: "App name (e.g., Focus Timer, Classroom Quiz…)", text: $genName)
                        HStack(spacing: 4) {
                            ForEach([("utility", "Utility"), ("timer", "Timer"), ("scratchpad", "Scratchpad")], id: \.0) { k, lbl in
                                Button { genTemplate = k } label: {
                                    Text(lbl).font(inter(12.5, genTemplate == k ? .semibold : .medium))
                                        .foregroundStyle(genTemplate == k ? Ink.text : Ink.muted)
                                        .padding(.horizontal, 12).frame(height: 28)
                                        .background(genTemplate == k ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                                }.buttonStyle(HandPlain()).handCursor()
                            }
                        }.padding(3).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        Field(prompt: "What should it do? (compiled to SwiftUI .app in ~/Applications/)", text: $genSummary)
                        if !genStatus.isEmpty {
                            Text(genStatus).font(inter(12.5)).foregroundStyle(genError ? Ink.alert : Ink.good).fixedSize(horizontal: false, vertical: true)
                        }
                        HStack {
                            Spacer()
                            Button(genBusy ? "Compiling…" : "Generate & Launch .app") {
                                let clean = genName.trimmingCharacters(in: .whitespacesAndNewlines)
                                guard !clean.isEmpty else { genError = true; genStatus = "Enter an app name first."; return }
                                genBusy = true; genError = false; genStatus = "Compiling SwiftUI .app…"
                                Task {
                                    let (ok, msg) = await s.generateMacApp(name: clean, summary: genSummary, template: genTemplate)
                                    genBusy = false; genError = !ok; genStatus = msg
                                }
                            }.buttonStyle(Pill(primary: true)).disabled(genBusy)
                        }
                    }.padding(20).frame(width: 500)
                }
            }
            if let r = selectedMod {
                ModalBackdrop(onDismiss: { selectedMod = nil }) {
                    VStack(alignment: .leading, spacing: 14) {
                        HStack {
                            Text(r.scope.isEmpty ? "Site Extension" : IdeStore.scopeName(r.scope)).font(inter(16, .semibold))
                            Spacer()
                            Button("Remove") { s.deleteRule(r.id); selectedMod = nil }.buttonStyle(Pill())
                            Button("Done") { selectedMod = nil }.buttonStyle(Pill(primary: true))
                        }
                        Text(r.text).font(inter(13.5)).foregroundStyle(Ink.muted).textSelection(.enabled)
                    }.padding(20).frame(width: 480).background(Ink.bg)
                }
            } else if let a = selected {
                let installed = s.apps.contains(where: { $0.slug == a.slug })
                ModalBackdrop(onDismiss: { selected = nil }) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            HStack {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(a.name).font(inter(18, .semibold)).textSelection(.enabled)
                                    if !a.tags.isEmpty { HStack(spacing: 5) { ForEach(a.tags, id: \.self) { Tag(text: $0) } } }
                                }
                                Spacer()
                                if installed { Button("Open") { selected = nil; s.openApp(a.slug) }.buttonStyle(Pill(primary: true)) }
                                else { Button("Install") { s.installAddon(a.slug); selected = nil }.buttonStyle(Pill(primary: true)) }
                                Button("Done") { selected = nil }.buttonStyle(Pill())
                            }
                            if !a.description.isEmpty { Text(a.description).font(inter(13.5)).foregroundStyle(Ink.muted).lineSpacing(3).textSelection(.enabled) }
                            if !a.howToUse.isEmpty {
                                Text("How to use").font(inter(13, .semibold)).foregroundStyle(Ink.text).padding(.top, 2)
                                VStack(alignment: .leading, spacing: 6) {
                                    ForEach(Array(a.howToUse.enumerated()), id: \.offset) { idx, step in
                                        Text("\(idx + 1). \(step)").font(inter(13)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            }
                        }.padding(22)
                    }.frame(width: 580, height: 500).background(Ink.bg)
                }
            }
        }
        }
    }
}

struct DevicesPage: View {
    @ObservedObject var s: IdeStore
    @ObservedObject private var wake = MacWakeWordListener.shared
    @State private var voice = IdeStore.shared.voiceSettings; @State private var savingVoice = false; @State private var revealPair = false; @State private var showChanges = false; @State private var showPairQr = false
    @State private var showAddLogin = false; @State private var credQuery = ""; @State private var loginSite = ""; @State private var loginUser = ""; @State private var loginPass = ""
    @State private var savingLogin = false; @State private var showMacPw = false; @State private var macPw = ""
    private func navRow(_ sym: String, _ title: String, _ detail: String, badge: String = "", action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: sym).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(inter(14, .medium)).foregroundStyle(Ink.text)
                    Text(detail).font(inter(12)).foregroundStyle(Ink.faint).lineLimit(1)
                }
                Spacer()
                if !badge.isEmpty { Tag(text: badge) }
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
            }.padding(.horizontal, 14).padding(.vertical, 12).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor()
    }
    private func saveVoice(runOn: String? = nil, autoPaste: Bool? = nil) {
        guard !savingVoice else { return }
        savingVoice = true
        Task {
            voice = await s.saveVoiceSettings(runOn: runOn, autoPaste: autoPaste)
            savingVoice = false
        }
    }
    private func icon(_ kind: String) -> String {
        let k = kind.lowercased()
        return k.contains("phone") || k.contains("android") ? "iphone" : k.contains("browser") ? "globe" : k.contains("vm") || k.contains("server") ? "server.rack" : k.contains("win") ? "pc" : k.contains("wear") ? "applewatch" : "laptopcomputer"
    }
    private func devRow<A: View>(_ sym: String, _ title: String, _ detail: String, monoDetail: Bool = false, @ViewBuilder actions: () -> A) -> some View {
        HStack(spacing: 12) {
            Image(systemName: sym).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(inter(14, .medium))
                Text(detail).font(monoDetail ? .system(size: 11.5, design: .monospaced) : inter(12)).foregroundStyle(Ink.faint).lineLimit(monoDetail ? 1 : 3).truncationMode(.middle)
            }
            Spacer()
            actions()
        }.padding(.horizontal, 14).padding(.vertical, 12)
    }
    private static let tabs: [(String, String, String)] = [
        ("general", "General & Autonomy", "slider.horizontal.3"),
        ("devices", "Devices & Pairing", "laptopcomputer.and.iphone"),
        ("ai", "AI & Harnesses", "cpu"),
        ("voice", "Voice & Transcriptions", "mic"),
        ("coach", "Life Coach", "calendar.badge.clock"),
        ("rules", "Rules & Vault", "checklist"),
        ("advanced", "Advanced", "wrench.and.screwdriver"),
    ]
    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Self.tabs, id: \.0) { id, label, sym in
                    let on = s.settingsTab == id
                    Button { s.settingsTab = id } label: {
                        HStack(spacing: 9) {
                            Image(systemName: sym).font(.system(size: 13.5)).foregroundStyle(on ? Ink.honey : Ink.muted).frame(width: 18)
                            Text(label).font(inter(13, on ? .semibold : .medium)).foregroundStyle(on ? Ink.text : Ink.muted).lineLimit(1)
                            Spacer(minLength: 0)
                        }.padding(.horizontal, 10).frame(height: 34)
                            .background(on ? Ink.honeyBg : Color.clear, in: RoundedRectangle(cornerRadius: 8))
                            .contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                }
                Spacer()
            }.padding(12).frame(width: 232).background(Ink.bg)
            Rectangle().fill(Ink.line).frame(width: 1)
            PageColumn(maxWidth: 780) {
                if s.settingsTab == "general" {
                    SectionLabel(text: "Agent Autonomy").padding(.leading, -6)
                    Card {
                        let m = s.autonomyMode
                        let desc = m == "autopilot" ? "Auto-allows Mac auth, Calendar/Reminders delete, rename, non-force git push & Hive.app relaunch. Outbound sends, payments & destructive deletes always ask." : (m == "high" ? "Auto-allows Mac auth, Calendar/Reminders delete, session rename & non-force git push. Outbound sends, payments & Hive.app restart ask first." : "Safe default — asks before Mac auth, deletes, renames, git push, Hive.app restarts & all outbound/destructive actions.")
                        devRow("bolt.shield", "Autonomy level", desc) {
                            HStack(spacing: 4) {
                                filterPill("Standard", active: m == "standard") { s.setAutonomyMode("standard") }
                                filterPill("High", active: m == "high") { s.setAutonomyMode("high") }
                                filterPill("Autopilot", active: m == "autopilot") { s.setAutonomyMode("autopilot") }
                            }
                        }
                        ForEach(s.approvalPolicies) { p in
                            Hair()
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(p.label).font(inter(13.5, .medium))
                                    Text(p.detail).font(inter(12)).foregroundStyle(Ink.faint).lineLimit(2)
                                }
                                Spacer()
                                if p.configurable {
                                    Button(p.allowed ? "Auto-allow" : "Ask first") { s.setApprovalPolicy(tool: p.tool, action: p.action, allow: !p.allowed) }
                                        .buttonStyle(Pill(primary: p.allowed)).fixedSize()
                                } else {
                                    Tag(text: "Always asks", color: Ink.muted, fill: Ink.hover).fixedSize()
                                }
                            }.padding(.horizontal, 14).padding(.vertical, 10)
                        }
                    }
                    SectionLabel(text: "Hive App & Updates").padding(.leading, -6)
                    Card {
                        devRow("arrow.down.circle", "Hive for Mac (\(s.appVersionLabel))", (s.macUpdateNeedsRestart || s.macUpdateAvailable) ? s.macUpdateDetail : "Up to date (install stages updates without restarting; drafts save automatically)") {
                            if s.macUpdateNeedsRestart {
                                Tag(text: "Restart ready", color: Ink.honey, fill: Ink.honeyBg); Button("Restart Hive") { s.restartToApplyMacUpdate() }.buttonStyle(Pill(primary: true))
                            } else if s.macUpdateAvailable {
                                Tag(text: "New version available", color: Ink.honey, fill: Ink.honeyBg); Button(s.macUpdateInstalling ? "Installing…" : "Install Update") { s.installMacApp() }.buttonStyle(Pill(primary: true)).disabled(s.macUpdateInstalling)
                            } else {
                                Tag(text: "Up to date", color: Ink.good, fill: Ink.goodBg); Button("Check for Updates") { s.refreshMacUpdateAvailability(announce: true) }.buttonStyle(Pill())
                            }
                        }
                        Hair()
                        devRow("square.and.arrow.up", "Share & Migrate Hive Setup", "Export PII-scrubbed Apps, rules & theme, or import with automatic migration") {
                            Button("Export Setup") { s.exportHiveSetup() }.buttonStyle(Pill())
                            Button("Import Setup") { s.importHiveSetup() }.buttonStyle(Pill())
                        }
                        if !s.buildChanges.isEmpty {
                            Hair()
                            VStack(alignment: .leading, spacing: 6) {
                                Button { showChanges.toggle() } label: {
                                    HStack(spacing: 6) {
                                        Text("\(s.buildNote) (\(s.buildChanges.count))").font(inter(12, .semibold)).foregroundStyle(Ink.muted)
                                        Image(systemName: showChanges ? "chevron.up" : "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.faint)
                                        Spacer()
                                    }.contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor()
                                if showChanges {
                                    ForEach(Array(s.buildChanges.enumerated()), id: \.offset) { _, c in
                                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                                            Text("•").foregroundStyle(Ink.honey)
                                            Text(c).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                                        }
                                    }
                                }
                            }.padding(.horizontal, 14).padding(.vertical, 10)
                        }
                    }
                } else if s.settingsTab == "devices" {
                    SectionLabel(text: "Pair Devices & Cloud Server").padding(.leading, -6)
                    Card {
                        devRow("link", "Pairing link", s.pairTicket.isEmpty ? "Generating pairing link…" : (revealPair ? s.pairTicket : "https://••••#••••"), monoDetail: true) {
                            Button("QR Code") { showPairQr = true }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty); Button("Copy link") { s.copyPairTicket() }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                            OverflowMenuButton(help: "Pairing link options") { close in
                                DarkPopoverRow(title: revealPair ? "Hide link" : "Reveal link", icon: revealPair ? "eye.slash" : "eye", disabled: s.pairTicket.isEmpty) { close(); revealPair.toggle() }
                                DarkPopoverRow(title: "Generate new code", icon: "arrow.clockwise") { close(); s.loadPairTicket(rotate: true) }
                            }
                        }
                        Hair()
                        if s.vmConnected {
                            devRow("cloud", "24/7 Cloud VM", "Connected") { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                        } else {
                            devRow("cloud", "24/7 Cloud VM (Free on Oracle)", "Optional always-on server via Cloudflare Edge.") {
                                Button("Deploy to Oracle") {
                                    s.copyPairTicket()
                                    if let u = URL(string: "https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip") { NSWorkspace.shared.open(u) }
                                    s.flash("Pairing link copied — paste it in Oracle Resource Manager and click Create.")
                                }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                                OverflowMenuButton(help: "Cloud VM options") { close in
                                    DarkPopoverRow(title: "Copy retry script", icon: "doc.on.doc", disabled: s.pairTicket.isEmpty) {
                                        close()
                                        NSPasteboard.general.clearContents(); NSPasteboard.general.setString("curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '\(s.pairTicket)'", forType: .string)
                                        s.flash("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens.")
                                    }
                                }
                            }
                        }
                    }.onAppear { if s.pairTicket.isEmpty { s.loadPairTicket(rotate: false) } }
                    SectionLabel(text: "Permissions & Browser").padding(.leading, -6)
                    Card {
                        let missing: [(String, String)] = [(!s.tccAx ? ("Accessibility", "Privacy_Accessibility") : nil), (!s.tccScreen ? ("Screen Recording", "Privacy_ScreenCapture") : nil), (!s.tccFda ? ("Full Disk Access", "Privacy_AllFiles") : nil)].compactMap { $0 }
                        devRow("checkmark.shield", "Mac Permissions", missing.isEmpty ? "Accessibility, Screen Recording & Full Disk Access granted" : "Missing: \(missing.map(\.0).joined(separator: ", "))") {
                            if let first = missing.first {
                                Tag(text: "\(3 - missing.count)/3", color: Ink.honey, fill: Ink.hover)
                                Button("Enable \(first.0)") { s.openPrivacyPane(first.1) }.buttonStyle(Pill(primary: true))
                            } else { Tag(text: "All granted", color: Ink.good, fill: Ink.goodBg) }
                        }
                        Hair()
                        let safariConnected = s.nodes.contains { n in n.kind == "browser" && n.seen > s.now - 90_000 && (n.engine == "safari" || (n.engine.isEmpty && n.name.localizedCaseInsensitiveContains("safari"))) }
                        devRow("safari", "Safari Extension", safariConnected ? "Connected" : "Bundled in Hive — turn on once in Safari Settings.") {
                            if safariConnected { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                            else { Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill()) }
                        }
                        Hair()
                        devRow("globe", "Chrome, Edge, or Brave", "Connect another browser on this Mac.") { Button("Set Up Chrome Extension") { s.getChromeExtension() }.buttonStyle(Pill()) }
                    }
                    SectionLabel(text: "Connected Devices").padding(.leading, -6)
                    Card {
                        if s.nodes.isEmpty { Text("No connected devices yet.").font(inter(13)).foregroundStyle(Ink.faint).padding(14) }
                        ForEach(Array(s.nodes.enumerated()), id: \.element.id) { i, n in
                            if i > 0 { Hair() }
                            HStack(spacing: 12) {
                                Image(systemName: icon(n.kind)).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                                Text(n.name.isEmpty ? n.kind : n.name).font(inter(14, .medium)).lineLimit(1)
                                Spacer()
                                if s.now - n.seen < 90_000 { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) } else { Text(IdeStore.ago(s.now, n.seen)).font(inter(12.5)).foregroundStyle(Ink.faint) }
                            }.padding(.horizontal, 14).frame(height: 48)
                        }
                    }
                } else if s.settingsTab == "ai" {
                    SectionLabel(text: "AI Accounts & Live Quota").padding(.leading, -6)
                    AccountsCard(s: s)
                    if !s.harnesses.isEmpty {
                        HStack(alignment: .firstTextBaseline) {
                            SectionLabel(text: "Coding Harnesses (MCP & Hooks)").padding(.leading, -6)
                            Spacer()
                            Button { s.scanHarnesses(connect: "all") } label: {
                                HStack(spacing: 6) { if s.connectingHarnesses { Spinner() }; Text(s.connectingHarnesses ? "Connecting…" : "Connect all") }
                            }.buttonStyle(Pill()).disabled(s.connectingHarnesses)
                        }
                        if !s.connectingHarnesses && !s.connectResult.isEmpty {
                            Text(s.connectResult).font(inter(12.5, .medium)).foregroundStyle(s.connectFailed ? Ink.alert : Ink.good)
                                .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .trailing).padding(.top, 4).padding(.bottom, 8)
                        }
                        Card {
                            ForEach(Array(s.harnesses.enumerated()), id: \.element.id) { i, h in
                                if i > 0 { Hair() }
                                HStack(spacing: 8) {
                                    Text(h.name).font(inter(14, .medium)).foregroundStyle(h.installed ? Ink.text : Ink.faint).lineLimit(1)
                                    Spacer()
                                    if !h.installed { Text("Not installed").font(inter(12.5)).foregroundStyle(Ink.faint) }
                                    if h.mcp { Tag(text: "MCP configured", color: Ink.muted, fill: Ink.hover) }
                                    if h.hooks { Tag(text: "Hooks configured", color: Ink.muted, fill: Ink.hover) }
                                    if h.installed && (!h.mcp || !h.hooks) { Button(h.mcp ? "Wire hooks" : "Connect") { s.scanHarnesses(connect: h.id) }.buttonStyle(Pill()).disabled(s.connectingHarnesses) }
                                }.padding(.horizontal, 14).frame(height: 48)
                            }
                        }
                    }
                } else if s.settingsTab == "voice" {
                    SectionLabel(text: "Voice & Dictation").padding(.leading, -6)
                    Card {
                        let localReady = VoiceEngine.shared.localReady, vmReady = voice.vmInstalled == true, ready = localReady || vmReady
                        let statusText = localReady ? (vmReady ? "Local & Server ready" : "Local ready") : (vmReady ? "Server ready" : "Download local model (~640 MB) for offline dictation")
                        let routeControls = HStack(spacing: 6) {
                            if !localReady {
                                Button(VoiceEngine.shared.phase == .installing ? "Downloading…" : "Download (~640 MB)") { VoiceEngine.shared.installLocal() }
                                    .buttonStyle(Pill(primary: true)).disabled(VoiceEngine.shared.phase == .installing)
                            }
                            filterPill("Local", active: voice.runOn == "local") { saveVoice(runOn: "local") }.disabled(savingVoice)
                            filterPill("Server", active: voice.runOn == "vm") { saveVoice(runOn: "vm") }.disabled(savingVoice)
                            Button { saveVoice(autoPaste: !voice.autoPaste) } label: {
                                HStack(spacing: 5) {
                                    Image(systemName: voice.autoPaste ? "checkmark.square.fill" : "square").font(.system(size: 13)).foregroundStyle(voice.autoPaste ? Ink.honey : Ink.faint)
                                    Text("Auto-paste").font(inter(12.5, .medium)).foregroundStyle(Ink.text)
                                }.padding(.horizontal, 6).frame(height: 28).contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).disabled(savingVoice)
                        }
                        let voiceInfo = HStack(spacing: 12) {
                            Image(systemName: "mic").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) { Text("On-device voice dictation").font(inter(14, .medium)); Tag(text: ready ? "Ready" : "Not installed", color: ready ? Ink.good : Ink.faint, fill: ready ? Ink.goodBg : Ink.hover) }
                                Text(statusText).font(inter(12)).foregroundStyle(Ink.faint)
                            }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 12) { voiceInfo; Spacer(minLength: 8); routeControls }
                            VStack(alignment: .leading, spacing: 10) { voiceInfo; routeControls.padding(.leading, 36) }
                        }.padding(.horizontal, 14).padding(.vertical, 12)
                        Hair()
                        let wakeDetail = !wake.statusNote.isEmpty ? wake.statusNote : (wake.enabled ? (wake.active ? "Listening on-device for “Hive” — opens Quick Bar automatically" : "Enabled — pauses automatically during fn dictation") : "Say “Hive” hands-free on your Mac to open Quick Bar for quick questions")
                        devRow("waveform", "Wake word “Hive”", wakeDetail) {
                            if wake.enabled { Tag(text: wake.active ? "Listening" : "Paused", color: wake.active ? Ink.good : Ink.muted, fill: wake.active ? Ink.goodBg : Ink.hover) }
                            Button(wake.enabled ? "Turn Off" : "Enable") { wake.setEnabled(!wake.enabled) }.buttonStyle(Pill(primary: !wake.enabled))
                        }
                        Hair()
                        let tts = s.ttsStatus, ttsReady = tts.anyReady
                        let ttsSub = tts.localInstalled ? (tts.vmInstalled ? "Local & Server ready" : "Local ready") : (tts.vmInstalled ? "Server ready" : "Download Kokoro-82M (~\(tts.sizeMb) MB) for natural read-aloud")
                        let ttsControls = HStack(spacing: 6) {
                            if !tts.localInstalled {
                                Button(s.ttsInstallingLocal ? "Downloading…" : "Download (~\(tts.sizeMb) MB)") { s.installLocalTts() }
                                    .buttonStyle(Pill(primary: true)).disabled(s.ttsInstallingLocal)
                            }
                            if ttsReady {
                                Button(s.ttsSpeaking ? "Stop" : "Test voice") {
                                    if s.ttsSpeaking { s.stopReadAloud() } else { s.playSpokenText("Hive Read Aloud is ready. Press Stop or Escape anytime.", label: "Voice test") }
                                }.buttonStyle(Pill())
                            }
                            filterPill("Local", active: tts.runOn == "local") { s.setTtsRunOn("local") }
                            filterPill("Server", active: tts.runOn == "vm") { s.setTtsRunOn("vm") }
                        }
                        let ttsInfo = HStack(spacing: 12) {
                            Image(systemName: "speaker.wave.2").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) { Text("Read aloud voice (Kokoro TTS)").font(inter(14, .medium)); Tag(text: ttsReady ? "Ready" : "Not installed", color: ttsReady ? Ink.good : Ink.faint, fill: ttsReady ? Ink.goodBg : Ink.hover) }
                                Text(ttsSub).font(inter(12)).foregroundStyle(Ink.faint)
                            }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 12) { ttsInfo; Spacer(minLength: 8); ttsControls }
                            VStack(alignment: .leading, spacing: 10) { ttsInfo; ttsControls.padding(.leading, 36) }
                        }.padding(.horizontal, 14).padding(.vertical, 12).onAppear { s.refreshTtsStatus() }
                    }
                    SectionLabel(text: "Voice Transcriptions").padding(.leading, -6)
                    Card {
                        EmbeddedSingleKBView(tab: "transcripts", version: s.lifeViewRev)
                            .frame(height: 440)
                    }
                } else if s.settingsTab == "coach" {
                    SectionLabel(text: "Life Coach").padding(.leading, -6)
                    Card {
                        let lp = s.lifePlanner
                        let sub = lp.lastError.isEmpty ? (lp.lastRunAt > 0 ? "Last plan \(IdeStore.ago(s.now, lp.lastRunAt))" : "Apple Calendar & Reminders") : lp.lastError
                        let info = HStack(spacing: 12) {
                            Image(systemName: "calendar.badge.clock").font(.system(size: 15)).foregroundStyle(lp.mode == "off" ? Ink.muted : Ink.honey).frame(width: 24)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Calendar & Reminders sync").font(inter(14, .medium))
                                Text(sub).font(inter(12)).foregroundStyle(lp.lastError.isEmpty ? Ink.faint : Ink.alert).lineLimit(2)
                            }
                        }
                        let ctls = HStack(spacing: 6) {
                            filterPill("Off", active: lp.mode == "off") { s.setLifePlannerMode("off") }
                            filterPill("Propose", active: lp.mode == "propose") { s.setLifePlannerMode("propose") }
                            filterPill("Auto-sync", active: lp.mode == "auto") { s.setLifePlannerMode("auto") }
                            Button("Open Coach ›") { s.openCoach() }.buttonStyle(Pill())
                            if !lp.appliedItems.isEmpty { Button("Undo") { s.undoLifePlan() }.buttonStyle(Pill()) }
                        }
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 12) { info; Spacer(minLength: 8); ctls }
                            VStack(alignment: .leading, spacing: 10) { info; ctls.padding(.leading, 36) }
                        }.padding(.horizontal, 14).padding(.vertical, 12)
                    }
                } else if s.settingsTab == "rules" {
                    SectionLabel(text: "Agent Rules, Context & Playbooks").padding(.leading, -6)
                    Card {
                        let ruleCount = s.rules.filter { !$0.isExtension }.count
                        navRow("checklist", "Agent Rules", "Standing instructions and boundaries followed across sessions", badge: ruleCount > 0 ? "\(ruleCount)" : "") { s.settingsOverlay = .rules }
                        Hair()
                        navRow("doc.text", "Context Summary", "Personal & workspace context shared once at session start") { s.settingsOverlay = .brief }
                        Hair()
                        navRow("book.closed", "Site Playbooks", "Verified browser automation recipes and selectors") { s.settingsOverlay = .playbooks }
                    }
                    SectionLabel(text: "Saved Logins & Mac Password").padding(.leading, -6)
                    Card {
                        VStack(alignment: .leading, spacing: 0) {
                            HStack(spacing: 12) {
                                Image(systemName: "key.fill").font(.system(size: 14)).foregroundStyle(s.macPasswordSaved ? Ink.good : Ink.muted).frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("Mac login password").font(inter(14, .medium))
                                    Text(s.macPasswordSaved ? "Saved in macOS Keychain for blind authentication." : "Save in macOS Keychain for blind authentication.").font(inter(12)).foregroundStyle(Ink.faint)
                                }
                                Spacer()
                                Button(showMacPw ? "Cancel" : (s.macPasswordSaved ? "Update" : "Save password")) { showMacPw.toggle(); macPw = "" }.buttonStyle(Pill())
                                if s.macPasswordSaved {
                                    OverflowMenuButton(help: "Mac password actions") { close in
                                        DarkPopoverRow(title: "Remove from Keychain", icon: "trash", destructive: true) { close(); s.deleteMacPassword() }
                                    }
                                }
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                            if showMacPw {
                                Hair()
                                HStack(spacing: 8) {
                                    SecureField("Mac login password (stored in macOS Keychain only)", text: $macPw).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    Button("Save to Keychain") { let pw = macPw; macPw = ""; if s.saveMacPassword(pw) { showMacPw = false } }.buttonStyle(Pill(primary: true)).disabled(macPw.isEmpty)
                                }.padding(.horizontal, 14).padding(.vertical, 10)
                            }
                            Hair()
                            HStack(spacing: 12) {
                                Button { s.expandSavedLogins.toggle() } label: {
                                    HStack(spacing: 12) {
                                        Image(systemName: "lock.shield").font(.system(size: 14)).foregroundStyle(Ink.muted).frame(width: 24)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text("Saved website logins").font(inter(14, .medium)).foregroundStyle(Ink.text)
                                            Text(s.credentials.isEmpty ? "Encrypted vault for blind sign-in" : "\(s.credentials.count) saved logins (encrypted; never shown to agents)").font(inter(12)).foregroundStyle(Ink.faint)
                                        }
                                        Spacer()
                                        Image(systemName: s.expandSavedLogins ? "chevron.up" : "chevron.down").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint)
                                    }.contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor()
                                Button(showAddLogin ? "Cancel" : "+ Add login") { showAddLogin.toggle(); if showAddLogin { s.expandSavedLogins = true } }.buttonStyle(Pill())
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                            if showAddLogin {
                                Hair()
                                VStack(spacing: 8) {
                                    HStack(spacing: 8) {
                                        TextField("Website (e.g. github.com)", text: $loginSite).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                        TextField("Username or email", text: $loginUser).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    }
                                    HStack(spacing: 8) {
                                        SecureField("Password (encrypted; never shown to agents)", text: $loginPass).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                        Button(savingLogin ? "Saving…" : "Save login") {
                                            let (st, us, pw) = (loginSite, loginUser, loginPass); savingLogin = true; loginPass = ""
                                            Task { if await s.addCredential(site: st, username: us, password: pw) { loginSite = ""; loginUser = ""; showAddLogin = false }; savingLogin = false }
                                        }.buttonStyle(Pill(primary: true)).disabled(savingLogin || loginSite.trimmingCharacters(in: .whitespaces).isEmpty || loginPass.isEmpty)
                                    }
                                }.padding(.horizontal, 14).padding(.vertical, 10)
                            }
                            if s.expandSavedLogins && !s.credentials.isEmpty {
                                let cq = credQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                                let matched = cq.isEmpty ? s.credentials : s.credentials.filter { $0.site.lowercased().contains(cq) || $0.username.lowercased().contains(cq) || $0.label.lowercased().contains(cq) }
                                Hair()
                                HStack(spacing: 8) {
                                    TextField("Filter \(s.credentials.count) saved logins…", text: $credQuery).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 30).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    if matched.count > 80 { Text("Showing 80 of \(matched.count)").font(inter(11.5)).foregroundStyle(Ink.faint) }
                                }.padding(.horizontal, 14).padding(.vertical, 9)
                                ForEach(matched.prefix(80)) { c in
                                    Hair()
                                    HStack(spacing: 12) {
                                        if c.kind == "card" { Text(c.label).font(inter(14, .medium)).frame(width: 170, alignment: .leading); Text("\(c.brand) •••• \(c.last4)").font(inter(13.5)).foregroundStyle(Ink.muted); Spacer() }
                                        else {
                                            Text(c.site).font(inter(14, .medium)).frame(width: 210, alignment: .leading).lineLimit(1)
                                            Text(c.username.isEmpty ? "(no username)" : c.username).font(inter(13.5)).foregroundStyle(Ink.muted).lineLimit(1)
                                            Spacer()
                                            OverflowMenuButton(help: "Login actions") { close in
                                                DarkPopoverRow(title: "Remove login", icon: "trash", destructive: true) { close(); s.removeCredential(c) }
                                            }
                                        }
                                    }.padding(.horizontal, 14).padding(.vertical, 8)
                                }
                            }
                        }
                    }
                } else {
                    SectionLabel(text: "Advanced").padding(.leading, -6)
                    Card {
                        devRow("wrench.and.screwdriver", "Developer Mode", s.developerMode ? "Shows AI/model/effort controls on Home and internal rule IDs" : "Auto-routes models cleanly; hides raw model pickers on Home") {
                            Button(s.developerMode ? "Turn Off" : "Enable") { s.setDeveloperMode(!s.developerMode) }.buttonStyle(Pill())
                        }
                        Hair()
                        navRow("shield.lefthalf.filled", "Autopilot & Device Management (Optional)", "Zero-prompt Mac permissions, silent browser extensions, Santa guardrails & Supervised iOS") { s.settingsOverlay = .autopilot }
                        Hair()
                        navRow("chart.bar.xaxis", "Archived & Tool Telemetry", "Restore archived memories and inspect feature & tool usage counts") { s.settingsOverlay = .diagnostics }
                    }
                }
            }
        }
        .onAppear { s.refreshMacUpdateAvailability(); s.scanHarnesses(); s.loadChangelog(); s.refreshProviders(); Task { voice = await s.loadVoiceSettings() }; if s.expandSavedLogins { s.settingsTab = "rules" } }
        .overlay {
            if showPairQr { QrPairingModal(s: s) { showPairQr = false } } else if let ov = s.settingsOverlay {
                ModalBackdrop(onDismiss: { s.settingsOverlay = nil }) {
                    VStack(spacing: 0) {
                        HStack(spacing: 10) {
                            Text(ov.title).font(inter(14.5, .semibold)).textSelection(.enabled)
                            Spacer()
                            Button("Done") { s.settingsOverlay = nil }.buttonStyle(Pill())
                        }.padding(.horizontal, 16).padding(.vertical, 10).background(Ink.card)
                        Hair()
                        if ov == .autopilot {
                            AutopilotOverlayContent(s: s)
                        } else {
                            EmbeddedSingleKBView(tab: ov.rawValue, version: s.lifeViewRev)
                        }
                    }.frame(width: 860, height: 600).background(Ink.bg)
                }
            }
        }
    }
}

struct AccountsCard: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        Card {
            ForEach(Array(s.providers.enumerated()), id: \.element.id) { i, p in
                if i > 0 { Hair() }
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(p.label).font(inter(14, .medium))
                            Text(p.detail).font(inter(12)).foregroundStyle(Ink.faint)
                        }
                        Spacer()
                        if p.signedIn {
                            if p.isDefault { Tag(text: "Default", color: Ink.honey, fill: Ink.honeyBg) }
                            else { Button("Set default") { s.setDefaultProvider(p.id) }.buttonStyle(Pill()); Tag(text: "Signed in", color: Ink.good, fill: Ink.goodBg) }
                        } else if p.installed && p.detail != "Checking…" { Button(p.pending ? "Retry" : "Sign in") { s.loginProvider(p.id) }.buttonStyle(Pill()) }
                    }
                    if p.signedIn, let q = s.quotas[p.id], !q.buckets.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(q.buckets) { b in
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 8) {
                                        Text(b.label).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                                        Spacer(minLength: 6)
                                        Text("\(b.remainingPct)% left").font(inter(12, .semibold).monospacedDigit())
                                            .foregroundStyle(b.remainingPct <= 10 ? Ink.alert : (b.remainingPct <= 30 ? Ink.honey : Ink.good))
                                        if !b.resetTime.isEmpty { Text(b.resetTime).font(inter(11)).foregroundStyle(Ink.faint) }
                                    }
                                    GeometryReader { geo in
                                        ZStack(alignment: .leading) {
                                            Capsule().fill(Ink.hover)
                                            Capsule().fill(b.remainingPct <= 10 ? Ink.alert : (b.remainingPct <= 30 ? Ink.honey : Ink.good))
                                                .frame(width: max(2, geo.size.width * CGFloat(b.remainingPct) / 100.0))
                                        }
                                    }.frame(height: 5)
                                }
                            }
                        }.padding(.top, 2)
                    }
                    if p.pending {
                        HStack(spacing: 10) {
                            if let u = URL(string: p.loginUrl), !p.loginUrl.isEmpty { Button("Open sign-in page") { NSWorkspace.shared.open(u) }.buttonStyle(Pill()) }
                            if !p.loginCode.isEmpty { Text("Code: \(p.loginCode)").font(mono(13)).foregroundStyle(Ink.honey).textSelection(.enabled) }
                        }
                        if p.needsCode { HStack(spacing: 8) { Field(prompt: "Paste sign-in code or callback URL…", text: Binding(get: { s.authCodes[p.id] ?? "" }, set: { s.authCodes[p.id] = $0 })) { s.submitAccountCode(p.id) }; Button("Submit") { s.submitAccountCode(p.id) }.buttonStyle(Pill(primary: true)) } }
                    }
                    if !p.loginError.isEmpty { Text(p.loginError).font(inter(12)).foregroundStyle(Ink.alert) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            if !s.quotas.isEmpty || s.loadingQuotas {
                Hair()
                HStack(spacing: 8) {
                    Text(s.loadingQuotas ? "Checking live CLI quota…" : "Live CLI quota (Antigravity & Codex)").font(inter(11.5)).foregroundStyle(Ink.faint)
                    Spacer()
                    Button(s.loadingQuotas ? "Checking…" : "Refresh quota") { s.refreshQuotas(force: true) }.buttonStyle(Pill()).disabled(s.loadingQuotas)
                }.padding(.horizontal, 14).padding(.vertical, 8)
            }
        }
    }
}
