import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
import WebKit
// MARK: - Workspace & Composer
struct WorkspaceElementRef: Codable, Equatable {
    let label: String
    let selector: String
    let tag: String
    let text: String
    let frameHref: String
    let cropPath: String

    var displayLabel: String {
        let base = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let raw = !base.isEmpty ? base : (!selector.isEmpty ? selector : (tag.isEmpty ? "Element" : tag))
        let one = raw.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        return one.count > 28 ? String(one.prefix(27)) + "…" : one
    }

    var encodedPayload: String {
        let enc = JSONEncoder(); enc.outputFormatting = [.sortedKeys]
        guard let d = try? enc.encode(self), let s = String(data: d, encoding: .utf8) else { return "" }
        return s
    }

    static func decode(_ raw: String) -> WorkspaceElementRef? {
        guard let d = raw.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(WorkspaceElementRef.self, from: d)
    }

    var markdownQuote: String {
        var header = "[Workspace element: `\(selector.isEmpty ? tag : selector)`"
        if !tag.isEmpty && !selector.lowercased().hasPrefix(tag.lowercased()) { header += " (\(tag))" }
        header += "]"
        let snippet = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if snippet.isEmpty { return "> \(header)" }
        let clean = snippet.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        let clipped = clean.count > 160 ? String(clean.prefix(159)) + "…" : clean
        return "> \(header) \"\(clipped)\""
    }
}

struct Workspace: View {
    @ObservedObject var s: IdeStore
    @State private var pendingQuote: (id: Int, text: String)?
    @State private var pendingElement: (id: Int, ref: WorkspaceElementRef)?
    @State private var pendingAttachments: [PendingAttachmentItem] = []
    @State private var focusComposerToken = 0
    @State private var subRailOpen = true
    @State private var inspectedTaskId: Int? = nil
    @State private var keepUnreadIds: Set<Int> = []
    private func addQuote(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        focusComposerToken += 1; pendingQuote = (id: focusComposerToken, text: trimmed)
    }
    private func addElement(_ ref: WorkspaceElementRef) {
        focusComposerToken += 1; pendingElement = (id: focusComposerToken, ref: ref)
    }
    private func addInlineAttachment(_ url: URL) {
        focusComposerToken += 1; pendingAttachments.append(PendingAttachmentItem(id: focusComposerToken, url: url))
    }
    private static let dropTypes: [UTType] = [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item]
    private func acceptDrop(_ providers: [NSItemProvider]) -> Bool {
        ChatAttachments.attachFromItemProviders(providers, attach: { addInlineAttachment($0) }, failed: { s.statusNote = "Couldn't read dropped file" })
    }
    private func finishInspecting(_ oldId: Int?, in panelTasks: [TaskItem]) {
        guard let oldId, let prev = panelTasks.first(where: { $0.id == oldId }) ?? s.tasks.first(where: { $0.id == oldId }) else { return }
        if IdeStore.shouldAutoMarkReadOnLeave(prev, keptUnread: keepUnreadIds) {
            s.setTaskReviewed(prev, reviewed: true, silent: true)
        }
    }
    private func selectPanelTask(_ nextId: Int?, in panelTasks: [TaskItem], sessionKey: String) {
        if inspectedTaskId != nextId { finishInspecting(inspectedTaskId, in: panelTasks) }
        inspectedTaskId = nextId
        if let nextId {
            keepUnreadIds.remove(nextId)
            s.rememberOpenedTask(nextId, forSession: sessionKey)
            s.fetchTaskOutcome(nextId)
            s.sessionTab = .tasks
        } else {
            s.activeOutcomeTaskId = nil
        }
    }

    var body: some View {
        let sessionKey = s.task?.groupKey ?? (s.selectedChat.map { "\($0)" } ?? "")
        let sessionTasks = s.task.flatMap { t in s.sessions.first { $0.id == t.groupKey }?.tasks } ?? []
        let hasChecklist = sessionTasks.contains { $0.mode == "checklist" }
        let visibleSessionTasks = BoardSession.visiblePanelTasks(in: sessionTasks)
        let hasCustomApp = s.task?.hasView ?? false
        let panelTasks = hasChecklist ? visibleSessionTasks : ((sessionTasks.count > 1 || (sessionTasks.count == 1 && !hasCustomApp)) ? sessionTasks : [])
        let sortedPanelTasks = IdeStore.sortPanelTasks(panelTasks)
        let focusSplitPanel = s.focusLayout ? IdeStore.splitFocusTasks(sortedPanelTasks) : (agent: sortedPanelTasks, personal: [])
        let defaultPanelList = focusSplitPanel.agent.isEmpty ? sortedPanelTasks : focusSplitPanel.agent
        let taskFirstDefault = !panelTasks.isEmpty && (s.sessionTab == .tasks || !hasCustomApp)
        let validInspectedId = inspectedTaskId.flatMap { id in panelTasks.contains(where: { $0.id == id }) ? id : nil }
        let rememberedId = s.lastOpenedTaskBySession[sessionKey].flatMap { rid in panelTasks.contains(where: { $0.id == rid }) ? rid : nil }
        let activeTaskId = taskFirstDefault ? (validInspectedId ?? rememberedId ?? defaultPanelList.first?.id) : nil
        let inspectedTask = activeTaskId.flatMap { id in panelTasks.first(where: { $0.id == id }) }
        let hasRail = s.selectedChat != nil && (!s.subagents.isEmpty || !panelTasks.isEmpty) && !s.onHome && !(s.inFolder && s.auditPlan != nil)
        let draftKey = s.activeDraftKey
        let filesBinding = s.filesBinding(for: draftKey)
        GeometryReader { geo in
            let sideRail = hasRail && geo.size.width >= 820
            HStack(spacing: 0) {
                if sideRail && subRailOpen {
                    SubagentsRail(
                        s: s,
                        tasks: panelTasks,
                        open: $subRailOpen,
                        selectedTaskId: activeTaskId,
                        onSelectTask: { selectPanelTask($0, in: panelTasks, sessionKey: sessionKey) },
                        onQuote: addQuote,
                        onLeaveTasks: { if hasCustomApp { s.sessionTab = .workspace; selectPanelTask(nil, in: panelTasks, sessionKey: sessionKey) } }
                    )
                    .frame(width: s.inspectedSubagent != nil ? min(430, geo.size.width * 0.40) : 300)
                    Rectangle().fill(Ink.line).frame(width: 1)
                }
                VStack(spacing: 0) {
                    if !s.subagents.isEmpty && !sideRail && !s.onHome && !(s.inFolder && s.auditPlan != nil) { SubagentsBar(s: s).padding(.horizontal, 24).padding(.top, 8).padding(.bottom, 4).frame(maxWidth: .infinity) }
                    if s.inFolder, let plan = s.auditPlan { CodebaseAuditView(plan: plan, s: s) }
                    else if s.dashboard && !s.inFolder {
                        if s.focusLayout, let hdrTask = inspectedTask ?? s.task { FocusSessionHeader(item: hdrTask, s: s, leadingInset: (sideRail && !subRailOpen) ? 132 : 0) }
                        if let item = inspectedTask, taskFirstDefault {
                            TaskOutcomeWorkspaceView(
                                item: item,
                                sessionTasks: panelTasks,
                                keptUnread: keepUnreadIds.contains(item.id),
                                s: s,
                                onQuote: addQuote,
                                onSelectTask: { selectPanelTask($0, in: panelTasks, sessionKey: sessionKey) },
                                onToggleKeepUnread: {
                                    if IdeStore.isPanelTaskUnread(item) {
                                        if keepUnreadIds.contains(item.id) { keepUnreadIds.remove(item.id) }
                                        else { keepUnreadIds.insert(item.id) }
                                    } else {
                                        keepUnreadIds.insert(item.id)
                                        s.setTaskReviewed(item, reviewed: false)
                                    }
                                }
                            ).id(item.id)
                        }
                        else if let t = s.task { ObjectiveDashboardView(t: t, onQuote: addQuote, onPickElement: addElement, onDropFile: { addInlineAttachment($0) }, s: s).id(t.id) }
                        else if s.selectedChat != nil { VStack(spacing: 8) { Spinner(); Text("Starting agent…").font(inter(13)).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity) }
                        else { AgentsPage(s: s) }
                    } else { ChatHistoryDropHost(s: s, onQuote: addQuote, attach: { addInlineAttachment($0) }, failed: { s.statusNote = "Couldn't read dropped picture" }) }
                    if !s.onHome && !s.viewingOrchestrator { Composer(s: s, files: filesBinding, pendingQuote: $pendingQuote, pendingElement: $pendingElement, pendingAttachments: $pendingAttachments, focusToken: focusComposerToken, fullWidth: sideRail && s.dashboard) }
                    if s.inFolder && s.showTerm { TerminalPane(s: s) }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .topLeading) {
                    if sideRail && !subRailOpen {
                        let railTasks = s.focusLayout ? IdeStore.splitFocusTasks(panelTasks).agent : panelTasks
                        let unreadTasks = railTasks.filter(IdeStore.isPanelTaskUnread).count
                        let activeTasks = railTasks.filter { !["done", "dropped", "needs"].contains($0.status) }.count
                        let pillLabel = !panelTasks.isEmpty && !s.subagents.isEmpty ? "Tasks & Subagents" : (!panelTasks.isEmpty ? "Tasks" : "Subagents")
                        let badgeNum = (unreadTasks + activeTasks) > 0 ? (unreadTasks + activeTasks) : (s.subagents.count + railTasks.count)
                        Button { subRailOpen = true } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "sidebar.left").font(.system(size: 11.5, weight: .medium)); Text(pillLabel).font(inter(12, .medium))
                                Text("\(badgeNum)").font(inter(11, .semibold)).foregroundStyle(Ink.onHoney).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.honey, in: Capsule())
                            }.foregroundStyle(Ink.text).padding(.horizontal, 10).frame(height: 28).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong))
                        }.buttonStyle(HandPlain()).handCursor().padding(.top, 10).padding(.leading, 16).help("Show Tasks & Subagents")
                    }
                }
            }
            .onAppear {
                // Lock the initially displayed task immediately so newly added tasks never replace what you are reading.
                if taskFirstDefault, let lockId = activeTaskId {
                    if inspectedTaskId != lockId { inspectedTaskId = lockId }
                    s.rememberOpenedTask(lockId, forSession: sessionKey)
                } else { s.activeOutcomeTaskId = nil }
            }
            .onChange(of: activeTaskId) { _, nextActiveId in
                if taskFirstDefault, let lockId = nextActiveId {
                    if inspectedTaskId != lockId { inspectedTaskId = lockId }
                    s.rememberOpenedTask(lockId, forSession: sessionKey)
                } else { s.activeOutcomeTaskId = nil }
            }
            .onChange(of: s.sessionTab) { _, _ in
                if s.dashboard && !s.inFolder, taskFirstDefault, let lockId = activeTaskId {
                    if inspectedTaskId != lockId { inspectedTaskId = lockId }
                    s.activeOutcomeTaskId = lockId
                } else { s.activeOutcomeTaskId = nil }
            }
            .onChange(of: s.selectedChat) { oldChat, _ in
                finishInspecting(inspectedTaskId ?? oldChat, in: panelTasks)
                inspectedTaskId = nil
                keepUnreadIds.removeAll()
                if taskFirstDefault, let lockId = rememberedId ?? defaultPanelList.first?.id {
                    inspectedTaskId = lockId
                    s.rememberOpenedTask(lockId, forSession: sessionKey)
                }
            }
            .onDisappear { finishInspecting(inspectedTaskId ?? s.selectedChat, in: panelTasks) }
            .onChange(of: subRailOpen) { _, isOpen in
                if !isOpen { finishInspecting(inspectedTaskId, in: panelTasks) }
            }
            .onDrop(of: Self.dropTypes, isTargeted: nil, perform: acceptDrop)
            .task(id: s.direct) { if s.direct { focusComposerToken += 1 } }
            .overlay {
                if !sideRail, let sub = s.inspectedSubagent {
                    ModalBackdrop(onDismiss: { s.inspectedSubagent = nil }) { SubagentHistorySheet(sub: sub, s: s) }
                }
            }
        }
    }
}

// A task's live view: the agent's own HTML (Hive's Design Kit and SDK already lead it), shown locked down. Hive's token
// never enters the page: stored media and Hive's font load through `hive-view:`, which this app answers itself, and the
// page's controls talk back through the "hive" message handler. No other network, no navigation, nothing stored.
private final class CachedSchemePayload: NSObject {
    let statusCode: Int; let headers: [String: String]; let data: Data
    init(statusCode: Int, headers: [String: String], data: Data) { self.statusCode = statusCode; self.headers = headers; self.data = data }
}

@MainActor final class WorkspaceBridge: ObservableObject {
    @Published var pointMode = false
    @Published var diagErrors: [[String: Any]] = []
    @Published var publishingAddon = false
    weak var webView: WKWebView?
    var onPickElement: ((WorkspaceElementRef) -> Void)?
    var latestErrorSummary: String { diagErrors.last?["msg"] as? String ?? "" }
    func resetErrors() { if !diagErrors.isEmpty { diagErrors.removeAll() } }
    func recordDiag(_ ev: [String: Any]) {
        guard let msg = ev["msg"] as? String, !msg.isEmpty else { return }
        if diagErrors.last?["msg"] as? String == msg && diagErrors.last?["kind"] as? String == ev["kind"] as? String { return }
        diagErrors.append(ev); if diagErrors.count > 50 { diagErrors.removeFirst(diagErrors.count - 50) }
    }
    func togglePoint(_ on: Bool? = nil) {
        pointMode = on ?? !pointMode
        webView?.evaluateJavaScript("window.__hiveSetPoint?.(\(pointMode ? "true" : "false"))", in: nil, in: .defaultClient) { _ in }
    }
    func sendDiagToAgent(taskId: Int) {
        guard taskId > 0, !diagErrors.isEmpty else { return }
        let batch = Array(diagErrors.suffix(15))
        let lines = batch.map { "[\($0["kind"] as? String ?? "error")] \($0["msg"] as? String ?? "")" }.joined(separator: "\n")
        let count = diagErrors.count; diagErrors.removeAll()
        Task {
            _ = await IdeStore.shared.api("POST", "/api/tasks/\(taskId)/action", body: [
                "kind": "diagnostics", "label": "Fix \(count) runtime error\(count == 1 ? "" : "s")",
                "prompt": "Fix these \(count) runtime error\(count == 1 ? "" : "s") captured in the live Workspace:\n\(lines)",
                "errors": batch,
            ], timeout: 30)
            IdeStore.shared.flash("Sent \(count) error\(count == 1 ? "" : "s") to agent")
        }
    }
    func saveAsAddon(taskId: Int, title: String) {
        guard taskId > 0, !publishingAddon else { return }
        publishingAddon = true
        Task {
            defer { publishingAddon = false }
            if let r = await IdeStore.shared.api("POST", "/api/tasks/\(taskId)/publish-addon", body: ["title": title], timeout: 30) as? [String: Any] {
                let name = (r["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? title
                let scrubbed = (r["redacted_count"] as? NSNumber)?.intValue ?? 0
                IdeStore.shared.flash(scrubbed > 0 ? "Saved add-on \"\(name)\" (\(scrubbed) personal items scrubbed)" : "Saved add-on \"\(name)\"")
                IdeStore.shared.refreshState()
            }
        }
    }
    func handlePointPick(payload: [String: Any], isMainFrame: Bool) {
        togglePoint(false)
        let selector = payload["selector"] as? String ?? "", tag = payload["tag"] as? String ?? ""
        let text = payload["text"] as? String ?? "", label = payload["label"] as? String ?? ""
        let frameHref = payload["frameHref"] as? String ?? "", rectDict = payload["rect"] as? [String: Any] ?? [:]
        Task {
            var localCropPath = ""
            if let wv = webView, wv.bounds.width > 16, wv.bounds.height > 16 {
                var ox: CGFloat = 0, oy: CGFloat = 0
                if !isMainFrame, let arg = safeJSONString([frameHref]) {
                    let off: [Double]? = await withCheckedContinuation { cont in
                        wv.evaluateJavaScript("window.__hiveFrameOffset?.(\(arg)[0])", in: nil, in: .defaultClient) { res in
                            cont.resume(returning: (try? res.get()) as? [Double])
                        }
                    }
                    if let off, off.count >= 2 { ox = CGFloat(off[0]); oy = CGFloat(off[1]) }
                }
                let rx = CGFloat((rectDict["x"] as? NSNumber)?.doubleValue ?? 0) + ox
                let ry = CGFloat((rectDict["y"] as? NSNumber)?.doubleValue ?? 0) + oy
                let rw = CGFloat((rectDict["w"] as? NSNumber)?.doubleValue ?? 0)
                let rh = CGFloat((rectDict["h"] as? NSNumber)?.doubleValue ?? 0)
                let raw = rw > 2 && rh > 2 ? CGRect(x: rx, y: ry, width: rw, height: rh).insetBy(dx: -16, dy: -16) : wv.bounds
                let clamped = raw.intersection(wv.bounds)
                let cfg = WKSnapshotConfiguration(); cfg.rect = clamped.width >= 16 && clamped.height >= 16 ? clamped : wv.bounds
                let img: NSImage? = await withCheckedContinuation { cont in wv.takeSnapshot(with: cfg) { img, _ in cont.resume(returning: img) } }
                if let img, let tiff = img.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]),
                   let saved = try? ChatAttachments.save(png, extension: "png") {
                    localCropPath = saved.path
                }
            }
            let ref = WorkspaceElementRef(label: label, selector: selector, tag: tag, text: text, frameHref: frameHref, cropPath: localCropPath)
            onPickElement?(ref)
        }
    }
}

private final class DropForwardingWebView: WKWebView {
    var onDropFile: ((URL) -> Void)?
    private static let dropImageTypes: [NSPasteboard.PasteboardType] = [
        .png, .tiff, NSPasteboard.PasteboardType("public.jpeg"), NSPasteboard.PasteboardType("public.heic"),
    ]
    private func canAttach(_ board: NSPasteboard) -> Bool {
        guard onDropFile != nil else { return false }
        return board.canReadObject(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true])
            || board.canReadObject(forClasses: [NSFilePromiseReceiver.self, NSImage.self], options: nil)
            || board.availableType(from: Self.dropImageTypes) != nil
    }
    private static func mimeType(for url: URL) -> String {
        switch url.pathExtension.lowercased() {
        case "png": return "image/png"
        case "jpg", "jpeg": return "image/jpeg"
        case "gif": return "image/gif"
        case "webp": return "image/webp"
        case "heic": return "image/heic"
        case "svg": return "image/svg+xml"
        case "pdf": return "application/pdf"
        case "txt", "md": return "text/plain"
        default: return UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        }
    }
    private static func payloadForFile(_ url: URL) -> [String: Any]? {
        guard let raw = try? Data(contentsOf: url), !raw.isEmpty, raw.count <= 12 * 1024 * 1024 else { return nil }
        let ext = url.pathExtension.lowercased()
        let (data, mime): (Data, String) = {
            if ext == "heic" || ext == "tiff" || ext == "tif",
               let img = NSImage(data: raw), let tiff = img.tiffRepresentation,
               let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                return (png, "image/png")
            }
            return (raw, mimeType(for: url))
        }()
        return ["name": url.lastPathComponent, "mime": mime, "size": data.count, "dataUrl": "data:\(mime);base64,\(data.base64EncodedString())"]
    }
    private func routeDroppedFiles(_ files: [URL]) {
        guard !files.isEmpty else { return }
        let fallback = onDropFile
        let probe = "Boolean(window.__hiveOnDrop || document.documentElement?.dataset?.hiveDropTarget === '1' || document.querySelector('[contenteditable=\"true\"],input[type=\"file\"],[data-hive-drop-target]'))"
        evaluateJavaScript(probe) { [weak self] val, _ in
            let pageHandles = (val as? Bool) ?? ((val as? NSNumber)?.boolValue ?? false)
            guard let self, pageHandles else {
                for u in files { fallback?(u) }
                return
            }
            let items = files.compactMap(Self.payloadForFile)
            guard !items.isEmpty, let jsArr = safeJSONString(items) else {
                for u in files { fallback?(u) }
                return
            }
            let js = "(()=>{const fs=\(jsArr);if(typeof window.__hiveOnDrop==='function'){try{if(window.__hiveOnDrop(fs)!==false)return true;}catch{}}window.dispatchEvent(new CustomEvent('hive:drop',{detail:{files:fs}}));return true;})()"
            self.evaluateJavaScript(js, completionHandler: nil)
        }
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        canAttach(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        canAttach(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender)
    }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        canAttach(sender.draggingPasteboard) || super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        guard onDropFile != nil else { return super.performDragOperation(sender) }
        let board = sender.draggingPasteboard
        if let urls = (board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL])?.filter({ !$0.hasDirectoryPath }), !urls.isEmpty {
            let saved = urls.compactMap { try? ChatAttachments.copy($0) }
            if !saved.isEmpty { routeDroppedFiles(saved); return true }
        }
        if ChatAttachments.receivePromises(board, attach: { [weak self] u in self?.routeDroppedFiles([u]) }, failed: { IdeStore.shared.statusNote = "Couldn't read dropped file" }) { return true }
        if let png = board.data(forType: .png), !png.isEmpty, let saved = try? ChatAttachments.save(png, extension: "png") { routeDroppedFiles([saved]); return true }
        if let jpg = board.data(forType: NSPasteboard.PasteboardType("public.jpeg")), !jpg.isEmpty, let saved = try? ChatAttachments.save(jpg, extension: "jpg") { routeDroppedFiles([saved]); return true }
        if let image = NSImage(pasteboard: board), let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]), let saved = try? ChatAttachments.save(png, extension: "png") {
            routeDroppedFiles([saved]); return true
        }
        return super.performDragOperation(sender)
    }
}

struct TaskDashboard: NSViewRepresentable {
    let id: Int; let version: Int64; var customPath: String? = nil; @Binding var loading: Bool; var bridge: WorkspaceBridge? = nil; var onDropFile: ((URL) -> Void)? = nil; var plannerFailed: (() -> Void)? = nil; var onEmpty: (() -> Void)? = nil; var onFailed: ((String) -> Void)? = nil
    static let base = URL(string: "hive-view://task/")!
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    static let appLock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: https: wss: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    // .page world (.atDocumentStart, all frames): 50-event ring buffer capturing console.error, window.onerror, unhandledrejection, failed fetch (>=400/throw), and WebSocket errors on local/hive-view origins.
    static let diagScript = #"""
    (()=>{const h=location.hostname,ok=location.protocol==='hive-view:'||h==='127.0.0.1'||h==='localhost'||h==='[::1]';if(!ok||window.__hiveDiagOn)return;window.__hiveDiagOn=1;const buf=window.__hiveDiag=[];const fmt=a=>{if(a instanceof Error)return a.stack||a.message;if(a&&typeof a==='object'){try{return JSON.stringify(a);}catch{}}return String(a);};const push=(kind,msg)=>{const m=String(msg||'').replace(/\s+/g,' ').trim().slice(0,280);if(!m)return;const ev={kind,msg:m,href:location.href,at:Date.now()};buf.push(ev);if(buf.length>50)buf.shift();try{window.webkit?.messageHandlers?.hiveDiag?.postMessage({count:buf.length,event:ev});}catch{}};const ce=console.error;if(typeof ce==='function')console.error=function(...a){try{push('console.error',a.map(fmt).join(' '));}catch{}return ce.apply(this,a);};addEventListener('error',e=>{const m=e.message||(e.target&&(e.target.src||e.target.href)?'Failed to load '+(e.target.src||e.target.href):'');if(m)push('error',m+(e.filename?' ('+e.filename.split('/').pop()+':'+e.lineno+')':''));},true);addEventListener('unhandledrejection',e=>push('unhandledrejection',fmt(e.reason)));const of=window.fetch;if(typeof of==='function')window.fetch=function(inp,init){const u=typeof inp==='string'?inp:(inp&&inp.url)||'',m=(init&&init.method)||(inp&&inp.method)||'GET';return of.apply(this,arguments).then(r=>{if(r&&r.status>=400)push('fetch',m+' '+u+' -> '+r.status);return r;},err=>{push('fetch',m+' '+u+' -> '+fmt(err));throw err;});};const OW=window.WebSocket;if(typeof OW==='function'){class HWS extends OW{constructor(u,p){super(...arguments);this.addEventListener('error',()=>push('websocket','WebSocket error: '+u));}}window.WebSocket=HWS;}})();
    """#
    // .defaultClient world (.atDocumentEnd, all frames): isolated Shadow DOM ⌖ Point-to-Edit element highlighter that embeds the clicked element inline into the main composer textbox (like @Quote).
    static let pointScript = #"""
    (()=>{if(window.__hivePtOn)return;window.__hivePtOn=1;let on=false,root=null,box=null,tag=null;const post=m=>{try{window.webkit?.messageHandlers?.hivePoint?.postMessage(m);}catch{}};window.__hiveFrameOffset=href=>{const fs=[...document.querySelectorAll('iframe')];const f=fs.find(x=>href&&x.src&&(x.src===href||href.startsWith(x.src)))||document.getElementById('lp-live')||fs.find(x=>x.getBoundingClientRect().width>40);if(!f)return[0,0];const r=f.getBoundingClientRect();return[Math.round(r.left),Math.round(r.top)];};const sel=el=>{if(!el||el.nodeType!==1)return'';if(el.id&&/^[A-Za-z_][\w-]*$/.test(el.id))return'#'+el.id;const out=[];for(let c=el;c&&c.nodeType===1&&c!==document.body&&c!==document.documentElement&&out.length<4;c=c.parentElement){if(c.id&&/^[A-Za-z_][\w-]*$/.test(c.id)){out.unshift('#'+c.id);break;}let s=c.tagName.toLowerCase();const cl=typeof c.className==='string'?c.className.trim().split(/\s+/).find(x=>/^[a-z][\w-]{1,22}$/i.test(x)):'';if(cl)s+='.'+cl;const sibs=c.parentElement?[...c.parentElement.children].filter(x=>x.tagName===c.tagName):[];if(sibs.length>1)s+=':nth-of-type('+(sibs.indexOf(c)+1)+')';out.unshift(s);}return out.join(' > ')||el.tagName.toLowerCase();};const lbl=el=>{const t=(el.getAttribute('aria-label')||el.innerText||el.value||el.getAttribute('placeholder')||'').replace(/\s+/g,' ').trim();const tg=el.tagName.toLowerCase();if(t)return(t.length>26?t.slice(0,25)+'…':t);return el.id?'#'+el.id:tg;};const mount=()=>{if(root)return root;const host=document.createElement('div');host.id='hive-pt-host';host.style.cssText='position:fixed;inset:0;pointer-events:none;z-index:2147483647';root=host.attachShadow({mode:'closed'});root.innerHTML='<style>.b{position:fixed;pointer-events:none;border:2px solid #5b9bf8;background:rgba(91,155,248,.13);border-radius:6px;display:none}.t{position:fixed;pointer-events:none;background:#15171c;color:#f3f4f6;border:1px solid #353a47;border-radius:6px;padding:2px 7px;font:11px/1.4 ui-monospace,Menlo,monospace;max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;display:none}</style><div class="b"></div><div class="t"></div>';box=root.querySelector('.b');tag=root.querySelector('.t');(document.documentElement||document.body).append(host);return root;};const hideAll=()=>{if(box)box.style.display='none';if(tag)tag.style.display='none';};const setMode=v=>{on=!!v;if(!on)hideAll();for(const f of document.querySelectorAll('iframe')){try{f.contentWindow?.postMessage({__hivePointMode:on},'*');}catch{}}};window.__hiveSetPoint=setMode;addEventListener('message',e=>{if(e.data&&typeof e.data.__hivePointMode==='boolean')setMode(e.data.__hivePointMode);});addEventListener('pointermove',e=>{if(!on)return;const el=document.elementFromPoint(e.clientX,e.clientY);if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME')return;mount();const r=el.getBoundingClientRect();Object.assign(box.style,{display:'block',left:r.left+'px',top:r.top+'px',width:r.width+'px',height:r.height+'px'});tag.textContent=lbl(el)+'  '+sel(el);Object.assign(tag.style,{display:'block',left:Math.max(6,Math.min(innerWidth-266,r.left))+'px',top:Math.max(6,r.top-24)+'px'});},true);addEventListener('click',e=>{const el=e.target&&e.target.nodeType===1?e.target:e.target?.parentElement;if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME'||(!on&&!e.altKey))return;e.preventDefault();e.stopImmediatePropagation();const r=el.getBoundingClientRect(),s=sel(el),tg=el.tagName.toLowerCase(),text=(el.innerText||el.getAttribute('aria-label')||el.value||'').trim().slice(0,200),label=lbl(el);const rect={x:Math.round(r.left),y:Math.round(r.top),w:Math.round(r.width),h:Math.round(r.height)};setMode(false);requestAnimationFrame(()=>requestAnimationFrame(()=>post({kind:'pick',selector:s,tag:tg,text,label,rect,frameHref:location.href})));},true);addEventListener('keydown',e=>{if(e.key==='Escape'&&on){e.preventDefault();setMode(false);post({kind:'mode',active:false});}},true);})();
    """#
    private static let mediaCache: NSCache<NSString, CachedSchemePayload> = { let c = NSCache<NSString, CachedSchemePayload>(); c.totalCostLimit = 64 * 1024 * 1024; return c }()
    private static let htmlCache: NSCache<NSString, NSData> = { let c = NSCache<NSString, NSData>(); c.totalCostLimit = 24 * 1024 * 1024; return c }()
    private static let mediaSession: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral; cfg.httpMaximumConnectionsPerHost = 8; cfg.timeoutIntervalForRequest = 30
        return URLSession(configuration: cfg)
    }()
    static func revealFallbackMs(for id: Int) -> Int { id == 0 ? 400 : 300 }
    static func cacheKey(for path: String, serverBase: String) -> String { serverBase.isEmpty ? path : "\(serverBase)|\(path)" }
    static func lifeFallbackCacheKey(for path: String, serverBase: String) -> String? {
        guard path.hasPrefix("/api/life/view?"), let comps = URLComponents(string: path) else { return nil }
        let items = comps.queryItems ?? [], filtered = items.filter { $0.name != "section" }
        guard filtered.count != items.count else { return nil }
        var base = comps; base.queryItems = filtered
        return base.string.map { cacheKey(for: $0, serverBase: serverBase) }
    }
    static func cachedHTML(for path: String, id: Int, serverBase: String = "") -> Data? {
        if let hit = htmlCache.object(forKey: cacheKey(for: path, serverBase: serverBase) as NSString) as Data? { return hit }
        return id == 0 ? lifeFallbackCacheKey(for: path, serverBase: serverBase).flatMap { htmlCache.object(forKey: $0 as NSString) as Data? } : nil
    }
    static func storeCachedHTML(_ data: Data, for path: String, id: Int, serverBase: String = "") {
        guard !data.isEmpty else { return }
        let nsData = data as NSData
        htmlCache.setObject(nsData, forKey: cacheKey(for: path, serverBase: serverBase) as NSString, cost: data.count)
        if id == 0, let fallback = lifeFallbackCacheKey(for: path, serverBase: serverBase) { htmlCache.setObject(nsData, forKey: fallback as NSString, cost: data.count) }
    }
    static func evictCachedHTML(for path: String, id: Int, serverBase: String = "") {
        htmlCache.removeObject(forKey: cacheKey(for: path, serverBase: serverBase) as NSString)
        if id == 0, let fallback = lifeFallbackCacheKey(for: path, serverBase: serverBase) { htmlCache.removeObject(forKey: fallback as NSString) }
    }
    static func jsonObjectRange(in data: Data, after marker: String) -> Range<Data.Index>? {
        guard let found = data.range(of: Data(marker.utf8)) else { return nil }
        var i = found.upperBound
        while i < data.endIndex, data[i] == 0x20 || data[i] == 0x09 { i = data.index(after: i) }
        guard i < data.endIndex, data[i] == 0x7B else { return nil }
        let start = i; var depth = 0, inString = false, escaped = false
        while i < data.endIndex {
            let b = data[i]
            if inString {
                if escaped { escaped = false } else if b == 0x5C { escaped = true } else if b == 0x22 { inString = false }
            } else if b == 0x22 { inString = true }
            else if b == 0x7B { depth += 1 }
            else if b == 0x7D { depth -= 1; if depth == 0 { return start..<data.index(after: i) } }
            i = data.index(after: i)
        }
        return nil
    }
    static func extractPlannerShellAndPayload(_ html: Data) -> (shell: Data, payload: [String: Any])? {
        guard let bootRange = jsonObjectRange(in: html, after: "const BOOT="),
              let payload = (try? JSONSerialization.jsonObject(with: html[bootRange])) as? [String: Any],
              payload["lp"] != nil else { return nil }
        let placeholder = Data("{}".utf8)
        var shell = Data(); shell.reserveCapacity(html.count - bootRange.count + 4)
        if let aboutRange = jsonObjectRange(in: html, after: "const about = "), aboutRange.upperBound <= bootRange.lowerBound {
            shell.append(html[html.startIndex..<aboutRange.lowerBound]); shell.append(placeholder)
            shell.append(html[aboutRange.upperBound..<bootRange.lowerBound])
        } else { shell.append(html[html.startIndex..<bootRange.lowerBound]) }
        shell.append(placeholder); shell.append(html[bootRange.upperBound..<html.endIndex])
        return (shell, payload)
    }
    static func replacingPlannerBoot(in html: Data, with payload: [String: Any]) -> Data? {
        guard let bootRange = jsonObjectRange(in: html, after: "const BOOT="),
              let rawJSON = safeJSONData(payload), let jsonText = String(data: rawJSON, encoding: .utf8) else { return nil }
        let safeText = jsonText.replacingOccurrences(of: "</", with: "<\\/").replacingOccurrences(of: "\u{2028}", with: "\\u2028").replacingOccurrences(of: "\u{2029}", with: "\\u2029")
        var updated = Data(); updated.reserveCapacity(html.count - bootRange.count + safeText.utf8.count)
        updated.append(html[html.startIndex..<bootRange.lowerBound]); updated.append(Data(safeText.utf8)); updated.append(html[bootRange.upperBound..<html.endIndex])
        return updated
    }
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading, bridge: bridge) }
    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration(); config.websiteDataStore = .nonPersistent()
        config.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { config.preferences.isElementFullscreenEnabled = true }
        config.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        config.userContentController.add(context.coordinator, name: "hive")
        if bridge != nil {
            config.userContentController.add(context.coordinator, contentWorld: .page, name: "hiveDiag")
            config.userContentController.add(context.coordinator, contentWorld: .defaultClient, name: "hivePoint")
            config.userContentController.addUserScript(WKUserScript(source: Self.diagScript, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: .page))
            config.userContentController.addUserScript(WKUserScript(source: Self.pointScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .defaultClient))
        }
        let view = DropForwardingWebView(frame: .zero, configuration: config); view.navigationDelegate = context.coordinator; view.uiDelegate = context.coordinator
        view.onDropFile = onDropFile
        if onDropFile != nil {
            view.registerForDraggedTypes([.fileURL, .png, .tiff, NSPasteboard.PasteboardType("public.jpeg"), NSPasteboard.PasteboardType("public.heic")] + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        }
        bridge?.webView = view
        view.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { view.underPageBackgroundColor = NSColor(Ink.bg) }
        view.alphaValue = 0; view.wantsLayer = true; view.layer?.cornerRadius = 16; view.layer?.masksToBounds = true
        return view
    }
    func updateNSView(_ view: WKWebView, context: Context) { (view as? DropForwardingWebView)?.onDropFile = onDropFile; context.coordinator.plannerFailed = plannerFailed; context.coordinator.onEmpty = onEmpty; context.coordinator.onFailed = onFailed; context.coordinator.bridge = bridge; bridge?.webView = view; context.coordinator.show(id, version, customPath: customPath, in: view, inViewUpdate: true) }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.cancel()
        view.stopLoading()
        view.navigationDelegate = nil; view.uiDelegate = nil
        let ucc = view.configuration.userContentController; ucc.removeAllUserScripts(); ucc.removeScriptMessageHandler(forName: "hive")
        ucc.removeScriptMessageHandler(forName: "hiveDiag", contentWorld: .page); ucc.removeScriptMessageHandler(forName: "hivePoint", contentWorld: .defaultClient)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", html = Data(), task = 0, loadedTask = Int.min, loadedPath = "", loadedServer = ""
        private var pendingDoc = Data(), docSeq = 0, fetchSeq = 0
        private var navigation: WKNavigation?, fetchTask: Task<Void, Never>?, revealTask: Task<Void, Never>?, fetching = Set<ObjectIdentifier>()
        private var downloads: [WKDownload: URL] = [:]
        private let loading: Binding<Bool>
        private var wantLoading = false
        var bridge: WorkspaceBridge?
        var plannerFailed: (() -> Void)?
        var onEmpty: (() -> Void)?
        var onFailed: ((String) -> Void)?
        private var plannerReady = false, docLoading = false
        private var pendingPlannerUpdate: (key: String, data: Data, payload: [String: Any])?
        init(loading: Binding<Bool>, bridge: WorkspaceBridge?) { self.loading = loading; self.bridge = bridge }
        func cancel() {
            shown = ""; navigation = nil; docLoading = false; fetchSeq += 1
            fetchTask?.cancel(); fetchTask = nil; revealTask?.cancel(); revealTask = nil
            pendingPlannerUpdate = nil; fetching.removeAll()
        }
        private func setLoading(_ on: Bool, deferUpdate: Bool = false) {
            wantLoading = on
            if !deferUpdate { if loading.wrappedValue != on { loading.wrappedValue = on }; return }
            guard loading.wrappedValue != on else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.wantLoading == on, self.loading.wrappedValue != on else { return }
                self.loading.wrappedValue = on
            }
        }
        /// Serve HTML via our WKURLSchemeHandler instead of WKWebView.loadHTMLString, avoiding WebKit's ~2 MB IPC drop/hang cliff.
        private func loadDoc(_ raw: Data, in view: WKWebView) {
            docSeq += 1; plannerReady = false; docLoading = true; pendingPlannerUpdate = nil
            let csp = (task == -3 || loadedPath.hasPrefix("/app/")) ? TaskDashboard.appLock : TaskDashboard.lock
            pendingDoc = Data(csp.utf8) + raw
            guard let url = URL(string: "hive-view://task/__doc/\(docSeq)") else { return }
            navigation = view.load(URLRequest(url: url))
        }
        private static func isLocalHost(_ host: String?) -> Bool { ["127.0.0.1", "localhost", "::1", "[::1]"].contains((host ?? "").lowercased()) }
        private static func uniqueDownloadURL(suggested: String) -> URL {
            let dir = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Downloads")
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let raw = (suggested as NSString).lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
            let base = (raw.isEmpty || raw == "." || raw == "..") ? "download" : raw
            let stem = (base as NSString).deletingPathExtension, ext = (base as NSString).pathExtension
            var dest = dir.appendingPathComponent(base), n = 1
            while FileManager.default.fileExists(atPath: dest.path) { dest = dir.appendingPathComponent(ext.isEmpty ? "\(stem) (\(n))" : "\(stem) (\(n)).\(ext)"); n += 1 }
            return dest
        }
        private func reveal(_ webView: WKWebView) {
            revealTask?.cancel(); revealTask = nil; setLoading(false)
            guard webView.alphaValue < 0.99 else { return }
            NSAnimationContext.runAnimationGroup { $0.duration = 0.10; webView.animator().alphaValue = 1 }
        }
        private func scheduleRevealFallback(id: Int, in view: WKWebView) {
            revealTask?.cancel()
            let ms = TaskDashboard.revealFallbackMs(for: id)
            revealTask = Task { [weak self, weak view] in
                try? await Task.sleep(for: .milliseconds(ms))
                guard !Task.isCancelled, let self, let view else { return }
                self.reveal(view)
            }
        }
        private func applyPlannerPayload(_ payload: [String: Any], updatedHTML: Data, key: String, in view: WKWebView) {
            view.callAsyncJavaScript("return window.updatePlanner(payload)", arguments: ["payload": payload], in: nil, in: .page) { [weak self, weak view] result in
                guard let self, let view, key == self.shown else { return }
                if case .failure = result {
                    self.plannerReady = false; self.html = updatedHTML; self.loadedTask = 0
                    self.loadDoc(updatedHTML, in: view); self.scheduleRevealFallback(id: 0, in: view)
                } else {
                    self.html = updatedHTML; self.loadedTask = 0; self.reveal(view)
                }
            }
        }
        private func startFullFetch(id: Int, path: String, serverBase: String, key: String, in view: WKWebView) {
            fetchTask?.cancel(); fetchSeq += 1; let seq = fetchSeq
            fetchTask = Task { [weak self, weak view] in
                defer { if let self, self.fetchSeq == seq { self.fetchTask = nil } }
                if id > 0 { await IdeStore.shared.flushPendingViewState(taskId: id) }
                let result = await IdeStore.shared.apiData("GET", path)
                guard !Task.isCancelled, let self, let view, key == self.shown else { return }
                guard let data = result, !data.isEmpty else {
                    if self.html.isEmpty {
                        let msg = IdeStore.shared.lastFailure.isEmpty ? "The page took too long or couldn’t be reached." : IdeStore.shared.lastFailure
                        if id == 0 { self.shown = ""; self.plannerFailed?() } else if id > 0 { self.onEmpty?(); self.onFailed?(msg) } else { self.onFailed?(msg) }
                    }
                    self.reveal(view); return
                }
                TaskDashboard.storeCachedHTML(data, for: path, id: id, serverBase: serverBase)
                guard data != self.html || id != self.loadedTask else { self.reveal(view); return }
                if id == 0, self.loadedTask == 0, !self.html.isEmpty,
                   let oldParsed = TaskDashboard.extractPlannerShellAndPayload(self.html),
                   let newParsed = TaskDashboard.extractPlannerShellAndPayload(data),
                   oldParsed.shell == newParsed.shell {
                    self.loadedPath = path; self.loadedServer = serverBase
                    if self.plannerReady { self.applyPlannerPayload(newParsed.payload, updatedHTML: data, key: key, in: view); return }
                    if self.docLoading { self.pendingPlannerUpdate = (key: key, data: data, payload: newParsed.payload); return }
                }
                let shouldBlank = self.html.isEmpty
                self.html = data; self.loadedTask = id; self.loadedPath = path; self.loadedServer = serverBase
                if shouldBlank { view.alphaValue = 0; self.setLoading(true) }
                self.bridge?.resetErrors(); self.loadDoc(data, in: view); self.scheduleRevealFallback(id: id, in: view)
            }
        }
        func show(_ id: Int, _ version: Int64, customPath: String? = nil, in view: WKWebView, inViewUpdate: Bool = false) {
            let path = customPath ?? (id == -2 ? "/api/tasks/\(IdeStore.shared.selectedChat ?? 0)/catchup/view?embed=1" : (id == -1 ? "/api/knowledge/view?tab=\(IdeStore.shared.kbViewTab)" : (id == 0 ? "/api/life/view?tab=\(IdeStore.shared.lifeViewTab)&section=\(IdeStore.shared.coachSection)&composer=host" : "/api/tasks/\(id)/view?composer=1")))
            let serverBase = IdeStore.shared.node?.base ?? ""
            let key = "\(id).\(version).\(path)"; guard key != shown else { return }; shown = key; task = id
            let isFirst = html.isEmpty || id != loadedTask
            if id == 0, loadedTask == 0, plannerReady, path == loadedPath, path.contains("tab=plan") {
                fetchTask?.cancel(); fetchSeq += 1; let seq = fetchSeq
                fetchTask = Task { [weak self, weak view] in
                    defer { if let self, self.fetchSeq == seq { self.fetchTask = nil } }
                    let result = await IdeStore.shared.api("GET", path + "&raw=1")
                    guard !Task.isCancelled, let self, let view, key == self.shown else { return }
                    guard let payload = result as? [String: Any], payload["lp"] != nil else { IdeStore.shared.flash("Couldn’t refresh schedule"); return }
                    if let curPayload = TaskDashboard.extractPlannerShellAndPayload(self.html)?.payload,
                       curPayload["coach_workspace"].flatMap({ safeJSONData($0, options: .sortedKeys) }) != payload["coach_workspace"].flatMap({ safeJSONData($0, options: .sortedKeys) }) {
                        self.startFullFetch(id: id, path: path, serverBase: serverBase, key: key, in: view); return
                    }
                    view.callAsyncJavaScript("return window.updatePlanner(payload)", arguments: ["payload": payload], in: nil, in: .page) { [weak self, weak view] result in
                        guard let self, let view, key == self.shown else { return }
                        if case .failure = result {
                            self.plannerReady = false
                            self.startFullFetch(id: id, path: path, serverBase: serverBase, key: key, in: view)
                        } else if let patched = TaskDashboard.replacingPlannerBoot(in: self.html, with: payload) {
                            self.html = patched; TaskDashboard.storeCachedHTML(patched, for: path, id: 0, serverBase: serverBase)
                        }
                    }
                }
                return
            }
            if isFirst, let cached = TaskDashboard.cachedHTML(for: path, id: id, serverBase: serverBase) {
                html = cached; loadedTask = id; loadedPath = path; loadedServer = serverBase
                view.alphaValue = 1; setLoading(false, deferUpdate: inViewUpdate); loadDoc(cached, in: view)
            } else if isFirst { setLoading(true, deferUpdate: inViewUpdate) }
            startFullFetch(id: id, path: path, serverBase: serverBase, key: key, in: view)
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let m = message.body as? [String: Any] else { return }
            if message.name == "hiveDiag" {
                if let ev = m["event"] as? [String: Any] { bridge?.recordDiag(ev) }
                return
            }
            if message.name == "hivePoint" {
                let kind = m["kind"] as? String ?? ""
                if kind == "mode" { bridge?.togglePoint(m["active"] as? Bool ?? false) }
                else if kind == "pick" { bridge?.handlePointPick(payload: m, isMainFrame: message.frameInfo.isMainFrame) }
                return
            }
            guard let type = m["type"] as? String else { return }
            if type == "pointToggle" { bridge?.togglePoint((m["body"] as? [String: Any])?["on"] as? Bool); return }
            let src = (m["sourceTask"] as? NSNumber)?.intValue ?? 0
            let body = m["body"] as? [String: Any] ?? [:]
            IdeStore.shared.viewMessage(src > 0 ? src : task, type, body) { [weak web = message.webView] ok, queued in
                guard let id = body["receipt"] as? String else { return }
                web?.callAsyncJavaScript("window.dispatchEvent(new CustomEvent('hive-coach', { detail: receipt }))",
                    arguments: ["receipt": ["id": id, "ok": ok, "queued": queued] as [String: Any]],
                    in: nil, in: .page, completionHandler: nil)
            }
        }
        func webView(_ webView: WKWebView, start schemeTask: WKURLSchemeTask) {
            let isGet = (schemeTask.request.httpMethod ?? "GET").uppercased() == "GET"
            guard isGet, let url = schemeTask.request.url else { return schemeTask.didFailWithError(URLError(.fileDoesNotExist)) }
            if url.path.hasPrefix("/__doc/") {
                let hdrs = ["Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store"]
                guard let answer = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: hdrs) else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                schemeTask.didReceive(answer); schemeTask.didReceive(pendingDoc); schemeTask.didFinish(); return
            }
            guard (url.path.hasPrefix("/api/files/") || url.path == "/inter.woff2" || url.path == "/api/knowledge/slice" || (url.path.hasPrefix("/api/tasks/") && (url.path.hasSuffix("/view") || url.path.hasSuffix("/context") || url.path.hasSuffix("/outcome/view")))),
                  !url.path.contains(".."),
                  let node = IdeStore.shared.node, let source = URL(string: node.base + url.path + (url.query.map { "?\($0)" } ?? "")) else { return schemeTask.didFailWithError(URLError(.fileDoesNotExist)) }
            let range = schemeTask.request.value(forHTTPHeaderField: "Range")
            let cacheable = range == nil && (url.path.hasPrefix("/api/files/") || url.path == "/inter.woff2")
            let cacheKey = "\(node.base)\(url.path)" as NSString
            if cacheable, let hit = TaskDashboard.mediaCache.object(forKey: cacheKey),
               let answer = HTTPURLResponse(url: url, statusCode: hit.statusCode, httpVersion: nil, headerFields: hit.headers) {
                schemeTask.didReceive(answer); schemeTask.didReceive(hit.data); schemeTask.didFinish(); return
            }
            var request = URLRequest(url: source); request.setValue("Bearer \(node.token)", forHTTPHeaderField: "Authorization")
            request.setValue(range, forHTTPHeaderField: "Range")
            let key = ObjectIdentifier(schemeTask); fetching.insert(key)
            Task { [weak self] in
                let got = try? await TaskDashboard.mediaSession.data(for: request)
                guard let self, self.fetching.remove(key) != nil else { return }
                guard let (data, response) = got, let http = response as? HTTPURLResponse else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                let hdrs = http.allHeaderFields as? [String: String] ?? [:]
                if cacheable && http.statusCode == 200 && data.count <= 16 * 1024 * 1024 {
                    TaskDashboard.mediaCache.setObject(CachedSchemePayload(statusCode: http.statusCode, headers: hdrs, data: data), forKey: cacheKey, cost: data.count)
                }
                guard let answer = HTTPURLResponse(url: url, statusCode: http.statusCode, httpVersion: nil, headerFields: hdrs) else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                schemeTask.didReceive(answer); schemeTask.didReceive(data); schemeTask.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop schemeTask: WKURLSchemeTask) { fetching.remove(ObjectIdentifier(schemeTask)) }
        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            if navigation === self.navigation, task != 0 { reveal(webView) }
        }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            guard navigation === self.navigation else { return }
            docLoading = false; shown = ""; pendingPlannerUpdate = nil
            if task == 0 { plannerFailed?() } else { onFailed?(error.localizedDescription) }
            reveal(webView)
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            self.webView(webView, didFail: navigation, withError: error)
        }
        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            docLoading = false; shown = ""; html = Data(); pendingPlannerUpdate = nil
            if task == 0 { plannerReady = false; plannerFailed?() } else { onFailed?("Page renderer crashed. Click Retry to reload.") }
            reveal(webView)
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation else { return }
            guard task == 0 else { docLoading = false; reveal(webView); return }
            webView.evaluateJavaScript("({ready: !!(document.querySelector('#lp-body > *') && typeof window.updatePlanner === 'function'), rendered: !!(document.querySelector('#lp-body > *') || document.getElementById('lp-bar') || (document.body && document.body.innerText.trim().length > 12))})") { [weak self, weak webView] val, _ in
                guard let self, let webView, navigation === self.navigation else { return }
                self.docLoading = false
                let dict = val as? [String: Any]
                self.plannerReady = (dict?["ready"] as? Bool) == true
                let rendered = (dict?["rendered"] as? Bool) == true
                if !rendered {
                    TaskDashboard.evictCachedHTML(for: self.loadedPath, id: 0, serverBase: self.loadedServer)
                    self.html = Data()
                    if self.fetchTask == nil && self.pendingPlannerUpdate == nil { self.plannerFailed?() }
                }
                self.reveal(webView)
                if let pending = self.pendingPlannerUpdate, pending.key == self.shown {
                    self.pendingPlannerUpdate = nil
                    if self.plannerReady {
                        self.applyPlannerPayload(pending.payload, updatedHTML: pending.data, key: pending.key, in: webView)
                    } else {
                        self.html = pending.data; self.loadedTask = 0
                        self.loadDoc(pending.data, in: webView)
                        self.scheduleRevealFallback(id: 0, in: webView)
                    }
                }
            }
        }
        private func openExternalWorkspaceURL(_ u: URL) {
            let sc = (u.scheme ?? "").lowercased()
            if ["http", "https"].contains(sc) { NSWorkspace.shared.open(u); return }
            if sc == TaskDashboard.base.scheme, u.path.hasPrefix("/api/files/"), !u.path.contains(".."), let node = IdeStore.shared.node {
                let sep = (u.query?.isEmpty == false) ? "&" : "?"
                let qs = (u.query?.isEmpty == false) ? "?\(u.query!)" : ""
                let k = node.token.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? node.token
                if let target = URL(string: "\(node.base)\(u.path)\(qs)\(sep)key=\(k)") { NSWorkspace.shared.open(target) }
            }
        }
        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let u = action.request.url { openExternalWorkspaceURL(u) }; return nil
        }
        func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
            let p = NSOpenPanel(); p.canChooseFiles = true; p.canChooseDirectories = parameters.allowsDirectories; p.allowsMultipleSelection = parameters.allowsMultipleSelection
            let done: (NSApplication.ModalResponse) -> Void = { completionHandler($0 == .OK ? p.urls : nil) }
            if let w = webView.window { p.beginSheetModal(for: w, completionHandler: done) } else { p.begin(completionHandler: done) }
        }
        func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
            let a = NSAlert(); a.messageText = message; a.addButton(withTitle: "OK")
            if let w = webView.window { a.beginSheetModal(for: w) { _ in completionHandler() } } else { a.runModal(); completionHandler() }
        }
        func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
            let a = NSAlert(); a.messageText = message; a.addButton(withTitle: "OK"); a.addButton(withTitle: "Cancel")
            if let w = webView.window { a.beginSheetModal(for: w) { completionHandler($0 == .alertFirstButtonReturn) } } else { completionHandler(a.runModal() == .alertFirstButtonReturn) }
        }
        func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String, defaultText: String?, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (String?) -> Void) {
            let a = NSAlert(); a.messageText = prompt; a.addButton(withTitle: "OK"); a.addButton(withTitle: "Cancel")
            let f = NSTextField(frame: NSRect(x: 0, y: 0, width: 260, height: 24)); f.stringValue = defaultText ?? ""; a.accessoryView = f; a.window.initialFirstResponder = f
            if let w = webView.window { a.beginSheetModal(for: w) { completionHandler($0 == .alertFirstButtonReturn ? f.stringValue : nil) } } else { completionHandler(a.runModal() == .alertFirstButtonReturn ? f.stringValue : nil) }
        }
        func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType, decisionHandler: @escaping (WKPermissionDecision) -> Void) {
            decisionHandler(origin.protocol.lowercased() == TaskDashboard.base.scheme || Self.isLocalHost(origin.host) ? .grant : .deny)
        }
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            let sc = (url.scheme ?? "").lowercased(), localHttp = sc == "http" && Self.isLocalHost(url.host)
            if action.shouldPerformDownload { return (localHttp || sc == "blob" || sc == "data" || sc == TaskDashboard.base.scheme) ? .download : .cancel }
            if sc == "blob" || sc == "data" || sc == "about" { return .allow }
            if action.navigationType == .linkActivated, (["http", "https"].contains(sc) || (sc == TaskDashboard.base.scheme && url.path.hasPrefix("/api/files/"))) {
                if action.targetFrame == nil || action.targetFrame?.isMainFrame == true || !localHttp { openExternalWorkspaceURL(url); return .cancel }
                return .allow
            }
            if localHttp && action.targetFrame?.isMainFrame == false { return .allow }
            if sc == TaskDashboard.base.scheme && action.targetFrame?.isMainFrame == false && url.path.hasPrefix("/api/files/") && !url.path.contains("..") { return .allow }
            return (sc == TaskDashboard.base.scheme && (url.path == "/" || url.path.hasPrefix("/__doc/") || (url.path.hasPrefix("/api/tasks/") && (url.path.hasSuffix("/view") || url.path.hasSuffix("/outcome/view"))))) ? .allow : .cancel
        }
        func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse) async -> WKNavigationResponsePolicy {
            let disp = (response.response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Content-Disposition")?.lowercased() ?? ""
            return (!response.canShowMIMEType || disp.contains("attachment")) ? .download : .allow
        }
        func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) { download.delegate = self }
        func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) { download.delegate = self }
        func download(_ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String, completionHandler: @escaping (URL?) -> Void) {
            let dest = Self.uniqueDownloadURL(suggested: suggestedFilename); downloads[download] = dest; completionHandler(dest)
        }
        func downloadDidFinish(_ download: WKDownload) {
            if let u = downloads.removeValue(forKey: download) { IdeStore.shared.statusNote = "Saved \(u.lastPathComponent) to Downloads" }
        }
        func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
            downloads.removeValue(forKey: download); IdeStore.shared.statusNote = "Download failed: \(error.localizedDescription)"
        }
    }
}
struct SubagentsBar: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        if !s.subagents.isEmpty {
            let pModel = s.task?.agentModel ?? "", pEff = s.task?.agentEffort ?? "", pDev = s.task?.device ?? ""
            VStack(alignment: .leading, spacing: 6) {
                SectionLabel(text: "Subagents", count: s.subagents.count).padding(.leading, -6)
                Card {
                    ForEach(Array(s.subagents.enumerated()), id: \.element.id) { i, sub in
                        if i > 0 { Hair() }
                        let diffSpec = (sub.model != pModel || sub.effort != pEff) ? [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " ") : ""
                        let diffDev = (!sub.device.isEmpty && sub.device != pDev) ? sub.device : ""
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(inter(13.5, .medium)).lineLimit(1)
                                    if !sub.status.isEmpty { Tag(text: sub.status, color: sub.status == "done" ? Ink.good : Ink.honey, fill: sub.status == "done" ? Ink.goodBg : Ink.honeyBg) }
                                    if !diffSpec.isEmpty { Tag(text: diffSpec) }
                                    if !diffDev.isEmpty { Tag(text: diffDev) }
                                }
                                if !sub.liveLine.isEmpty { Text(sub.liveLine).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2) }
                            }
                            Spacer(minLength: 6)
                            Button(sub.kind == "child_task" ? "Open ›" : "History ›") { s.openSubagentHistory(sub) }.buttonStyle(Pill())
                        }.padding(.horizontal, 14).padding(.vertical, 10)
                    }
                }
            }
        }
    }
}

private struct WorkingRing: View {
    var size: CGFloat = 11
    @State private var spinning = false
    var body: some View {
        ZStack {
            Circle().stroke(Ink.strong, lineWidth: 1.6)
            Circle().trim(from: 0, to: 0.30)
                .stroke(Ink.honey, style: StrokeStyle(lineWidth: 1.6, lineCap: .round))
                .rotationEffect(.degrees(spinning ? 360 : 0))
                .animation(spinning ? .linear(duration: 0.9).repeatForever(autoreverses: false) : .default, value: spinning)
        }
        .frame(width: size, height: size)
        .onAppear { spinning = false; DispatchQueue.main.async { spinning = true } }
        .onDisappear { spinning = false }
        .accessibilityLabel("Working")
    }
}

struct SubagentsRail: View {
    @ObservedObject var s: IdeStore
    var tasks: [TaskItem] = []
    @Binding var open: Bool
    var selectedTaskId: Int? = nil
    var onSelectTask: (Int?) -> Void = { _ in }
    var onQuote: ((String) -> Void)? = nil
    var onLeaveTasks: () -> Void = {}
    @State private var openedSteps: Set<Int> = []
    @State private var selectedTab = 0 // 0 = Tasks, 1 = Subagents
    @State private var unreadOnly = false
    @State private var expandedThreads: Set<Int> = []

    private var activeTab: Int {
        if tasks.isEmpty { return 1 }
        if s.subagents.isEmpty { return 0 }
        return selectedTab
    }

    var body: some View {
        let pModel = s.task?.agentModel ?? "", pEff = s.task?.agentEffort ?? "", pDev = s.task?.device ?? ""
        let sortedTasks = IdeStore.sortPanelTasks(tasks)
        let split = s.focusLayout ? IdeStore.splitFocusTasks(sortedTasks) : (agent: sortedTasks, personal: [])
        let agentTasks = split.agent, personalTasks = split.personal
        let unreadCount = agentTasks.filter(IdeStore.isPanelTaskUnread).count
        let activeCount = agentTasks.filter { !["done", "dropped", "needs"].contains($0.status) }.count
        let both = !tasks.isEmpty && !s.subagents.isEmpty
        VStack(spacing: 0) {
            if let rawSub = s.inspectedSubagent {
                let sub = s.subagents.first(where: { $0.id == rawSub.id }) ?? rawSub
                let isErr = sub.status == "error" || sub.status == "failed"
                HStack(spacing: 8) {
                    Button { s.inspectedSubagent = nil } label: {
                        HStack(spacing: 4) { Image(systemName: "chevron.left").font(.system(size: 10.5, weight: .semibold)); Text("Subagents").font(Ink.metaFont(.medium)) }
                            .foregroundStyle(Ink.muted).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer(minLength: 4)
                    Button { s.refreshInspectedSubagent() } label: { Image(systemName: "arrow.clockwise").font(.system(size: 11.5)).foregroundStyle(Ink.muted).frame(width: 24, height: 24).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Refresh subagent history")
                    Button { open = false } label: { Image(systemName: "sidebar.left").font(.system(size: 12.5)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Collapse panel")
                }.padding(.horizontal, 14).padding(.vertical, 10)
                HStack(spacing: 6) {
                    if sub.isWorking { WorkingRing(size: 11) }
                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.semibold)).lineLimit(1)
                    if sub.isWorking || isErr { Tag(text: sub.status, color: isErr ? Ink.alert : Ink.honey, fill: isErr ? Ink.alertBg : Ink.honeyBg).fixedSize() }
                    Spacer(minLength: 0)
                }.padding(.horizontal, 14).padding(.bottom, 10)
                Hair()
                SubagentHistoryBody(sub: sub, s: s, opened: $openedSteps)
            } else {
                HStack(spacing: 8) {
                    let taskBadge = (unreadCount + activeCount) > 0 ? (unreadCount + activeCount) : agentTasks.count
                    if both {
                        HStack(spacing: 2) {
                            railTab("Tasks", count: taskBadge, highlight: unreadCount > 0, active: activeTab == 0) { selectedTab = 0 }
                            railTab("Subagents", count: s.subagents.count, highlight: false, active: activeTab == 1) { selectedTab = 1; onLeaveTasks() }
                        }
                        .padding(2)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 9))
                        .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Ink.line))
                    } else {
                        HStack(spacing: 6) {
                            Text(activeTab == 0 ? "Tasks" : "Subagents").font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.muted)
                            Badge(count: activeTab == 0 ? taskBadge : s.subagents.count)
                        }
                    }
                    Spacer(minLength: 4)
                    Button { open = false } label: { Image(systemName: "sidebar.left").font(.system(size: 12.5)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Collapse panel")
                }.padding(.horizontal, 12).padding(.vertical, 9)
                Hair()
                if activeTab == 0 {
                    HStack(spacing: 6) {
                        Button { unreadOnly = false } label: {
                            Text("All").font(Ink.metaFont(.medium))
                                .foregroundStyle(unreadOnly ? Ink.muted : Ink.text)
                                .padding(.horizontal, 8).padding(.vertical, 3)
                                .background(unreadOnly ? Color.clear : Ink.hover, in: Capsule())
                        }.buttonStyle(HandPlain()).handCursor()
                        Button { unreadOnly = true } label: {
                            HStack(spacing: 4) {
                                Text("Unread").font(Ink.metaFont(.medium))
                                if unreadCount > 0 {
                                    Text("\(unreadCount)").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.honey)
                                }
                            }
                            .foregroundStyle(unreadOnly ? Ink.text : Ink.muted)
                            .padding(.horizontal, 8).padding(.vertical, 3)
                            .background(unreadOnly ? Ink.hover : Color.clear, in: Capsule())
                        }.buttonStyle(HandPlain()).handCursor()
                        Spacer()
                        if activeCount > 0 {
                            Text("\(activeCount) active").font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                        }
                    }
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    Hair()
                }
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        if activeTab == 0 {
                            let shownTasks = unreadOnly ? agentTasks.filter(IdeStore.isPanelTaskUnread) : agentTasks
                            if shownTasks.isEmpty && personalTasks.isEmpty {
                                Text(unreadOnly ? "All caught up — no unread tasks." : "No tasks yet.")
                                    .font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.vertical, 16).padding(.horizontal, 6)
                            }
                            let grouped = unreadOnly ? shownTasks.map { TaskThreadGroup(rootId: $0.id, head: $0, older: []) } : Self.groupThreads(shownTasks)
                            ForEach(grouped, id: \.head.id) { thread in
                                let item = thread.head
                                let kids = thread.older
                                let isOpen = expandedThreads.contains(thread.rootId) || kids.contains { IdeStore.isPanelTaskUnread($0) || $0.id == selectedTaskId }
                                VStack(alignment: .leading, spacing: 6) {
                                    taskSidebarRow(item, threadCount: kids.isEmpty ? 0 : kids.count + 1, threadOpen: isOpen, onToggleThread: {
                                        if isOpen { expandedThreads.remove(thread.rootId) } else { expandedThreads.insert(thread.rootId) }
                                    })
                                    if isOpen && !kids.isEmpty {
                                        VStack(alignment: .leading, spacing: 6) {
                                            ForEach(kids) { child in
                                                taskSidebarRow(child, threadCount: 0, threadOpen: false, indented: true, onToggleThread: nil)
                                            }
                                        }.padding(.leading, 14)
                                    }
                                }
                            }
                            if !personalTasks.isEmpty {
                                FocusPersonalDisclosure(items: personalTasks, selectedTaskId: selectedTaskId, s: s, onSelectTask: onSelectTask)
                            }
                        } else {
                            ForEach(s.subagents) { sub in
                                let diffSpec = (sub.model != pModel || sub.effort != pEff) ? [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " ") : ""
                                let diffDev = (!sub.device.isEmpty && sub.device != pDev) ? sub.device : ""
                                let isErr = sub.status == "error" || sub.status == "failed"
                                VStack(alignment: .leading, spacing: 6) {
                                    HStack(spacing: 6) {
                                        if sub.isWorking { WorkingRing(size: 10) }
                                        Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.semibold)).lineLimit(1)
                                        if sub.isWorking || isErr { Tag(text: sub.status, color: isErr ? Ink.alert : Ink.honey, fill: isErr ? Ink.alertBg : Ink.honeyBg).fixedSize() }
                                        Spacer(minLength: 0)
                                        Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                    }
                                    Text(sub.liveLine.isEmpty ? (sub.status == "done" ? "Finished" : "Working…") : sub.liveLine)
                                        .font(Ink.metaFont).foregroundStyle(sub.liveLine.isEmpty ? Ink.faint : Ink.muted).lineLimit(3)
                                    if !diffSpec.isEmpty || !diffDev.isEmpty {
                                        HStack(spacing: 4) {
                                            if !diffSpec.isEmpty { Tag(text: diffSpec).lineLimit(1) }
                                            if !diffDev.isEmpty { Tag(text: diffDev).lineLimit(1).truncationMode(.middle) }
                                        }
                                    }
                                }.padding(12).background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
                                    .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(sub.isWorking ? Ink.honey.opacity(0.35) : Ink.line))
                                    .contentShape(RoundedRectangle(cornerRadius: 12))
                                    .onTapGesture { selectedTab = 1; onLeaveTasks(); s.openSubagentHistory(sub) }.handCursor()
                            }
                        }
                    }.padding(12)
                }.scrollIndicators(.never)
            }
        }
        .frame(maxHeight: .infinity).background(Ink.bg)
        .onChange(of: s.selectedChat) { _, _ in selectedTab = tasks.isEmpty ? 1 : 0 }
    }

    private struct TaskThreadGroup {
        let rootId: Int
        let head: TaskItem
        let older: [TaskItem]
    }
    private static func groupThreads(_ items: [TaskItem]) -> [TaskThreadGroup] {
        var order: [Int] = []
        var buckets: [Int: [TaskItem]] = [:]
        for it in items {
            let root = it.threadRootId > 0 ? it.threadRootId : it.id
            if buckets[root] == nil { order.append(root) }
            buckets[root, default: []].append(it)
        }
        return order.compactMap { root in
            guard let list = buckets[root], !list.isEmpty else { return nil }
            let sorted = list.sorted { $0.updated > $1.updated || ($0.updated == $1.updated && $0.id > $1.id) }
            return TaskThreadGroup(rootId: root, head: sorted[0], older: Array(sorted.dropFirst()))
        }
    }
    static func workingHint(for item: TaskItem, nowMs: Int64) -> String? {
        guard item.status == "working" else { return nil }
        let clean = item.progress
            .replacingOccurrences(of: #"^\s*\[(?:working|running|in[\s_-]*progress)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive])
            .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        let isGeneric = clean.range(of: #"^(?:working|running|in[\s_-]*progress|started|starting|active|processing|busy|open|pending|queued)(?:\.{1,3}|…)?$"#, options: [.regularExpression, .caseInsensitive]) != nil
        if !clean.isEmpty && !isGeneric && clean.caseInsensitiveCompare(item.title.trimmingCharacters(in: .whitespacesAndNewlines)) != .orderedSame {
            return clean
        }
        let fmtMins: (Int) -> String = { m in
            if m < 60 { return "\(m)m" }
            let h = m / 60, rm = m % 60
            return rm > 0 ? "\(h)h \(rm)m" : "\(h)h"
        }
        let refNow = nowMs > 0 ? nowMs : Int64(Date().timeIntervalSince1970 * 1000)
        let activeFromServer = item.activeMins > 0 ? Int(item.activeMins.rounded()) : 0
        let elapsedMins = activeFromServer > 0 ? activeFromServer : (item.startedAt > 0 ? Int(max(0, refNow - item.startedAt) / 60_000) : 0)
        let estMins = max(0, item.estimatedMins)
        if elapsedMins > 0 && estMins > 0 { return "Running (\(fmtMins(elapsedMins)) / ~\(fmtMins(estMins)))" }
        if elapsedMins > 0 { return "Running (\(fmtMins(elapsedMins)))" }
        if estMins > 0 { return "Working (~\(fmtMins(estMins)))" }
        return "Working…"
    }

    static func needsHint(for item: TaskItem) -> String? {
        guard item.status == "needs" else { return nil }
        let raw = [item.question, item.need, item.why]
            .map { $0.replacingOccurrences(of: #"^\s*\[blocked\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive]).trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty } ?? ""
        guard item.hasPendingApproval || !raw.isEmpty else { return nil }
        let label = item.effectiveNeedsIsError ? "Needs attention" : (item.hasPendingApproval ? "Approval needed" : "Waiting for you")
        let lowTitle = item.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lowTitle.contains(label.lowercased()) || lowTitle.hasPrefix("waiting for ") { return nil }
        return label
    }

    @ViewBuilder
    private func taskSidebarRow(_ item: TaskItem, threadCount: Int, threadOpen: Bool, indented: Bool = false, onToggleThread: (() -> Void)?) -> some View {
        let isDone = item.status == "done", isNeeds = item.status == "needs", isWorking = item.status == "working", isWaitingOn = item.status == "waiting_on"
        let isNeedsErr = isNeeds && item.effectiveNeedsIsError
        let isUnread = IdeStore.isPanelTaskUnread(item)
        let isSelected = selectedTaskId == item.id
        let unmetDeps = item.dependsOn.compactMap { did in tasks.first(where: { $0.id == did && $0.status != "done" }) }
        HStack(alignment: .top, spacing: 8) {
            if isWorking {
                WorkingRing(size: 11).frame(width: 13, height: 13).padding(.top, 2)
            } else if isNeeds {
                Image(systemName: "exclamationmark.circle.fill").font(.system(size: 13)).foregroundStyle(isNeedsErr ? Ink.alert : Ink.honey).padding(.top, 2)
            } else if isUnread {
                Circle().fill(Ink.honey).frame(width: 7, height: 7).padding(.top, 5)
            } else if isWaitingOn || (!unmetDeps.isEmpty && !isDone) {
                Image(systemName: "clock").font(.system(size: 13)).foregroundStyle(Ink.muted).padding(.top, 2)
            } else {
                Image(systemName: isDone ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 13))
                    .foregroundStyle(isDone ? Ink.good : Ink.faint)
                    .padding(.top, 2)
            }
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(item.title).font(Ink.metaFont(.medium))
                        .foregroundStyle(isDone && !isUnread && !isSelected ? Ink.muted : Ink.text).lineLimit(2)
                    Spacer(minLength: 4)
                    if threadCount > 1, let onToggleThread {
                        Button(action: onToggleThread) {
                            HStack(spacing: 2) {
                                Text("\(threadCount)").font(Ink.metaFont(.semibold))
                                Image(systemName: threadOpen ? "chevron.down" : "chevron.right").font(.system(size: 8.5, weight: .semibold))
                            }
                            .foregroundStyle(Ink.muted)
                            .padding(.horizontal, 5).padding(.vertical, 1.5)
                            .background(Ink.hover, in: Capsule())
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                    if item.updated > 0 {
                        Text(IdeStore.ago(s.now, item.updated))
                            .font(Ink.metaFont)
                            .foregroundStyle(isSelected ? Ink.honey : Ink.faint)
                            .fixedSize()
                    }
                }
                if let hint = Self.workingHint(for: item, nowMs: s.now) {
                    Text(hint)
                        .font(Ink.metaFont(.medium).monospacedDigit())
                        .foregroundStyle(Ink.honey.opacity(0.85))
                        .lineLimit(1)
                        .truncationMode(.tail)
                } else if !isDone, let firstDep = unmetDeps.first {
                    let depLabel = unmetDeps.count > 1 ? "After \(firstDep.title) +\(unmetDeps.count - 1)" : "After \(firstDep.title)"
                    HStack(spacing: 4) {
                        Image(systemName: "link").font(.system(size: 9.5))
                        Text(depLabel)
                            .font(Ink.metaFont).lineLimit(1)
                    }.foregroundStyle(Ink.honey.opacity(0.9))
                } else if let hint = Self.needsHint(for: item) {
                    Text(hint)
                        .font(Ink.metaFont(.medium))
                        .foregroundStyle(isNeedsErr ? Ink.alert.opacity(0.9) : Ink.honey.opacity(0.85))
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 10).padding(.vertical, indented ? 7 : 9)
        .background(isSelected ? Ink.hover : Ink.card, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(isSelected ? Ink.honey : (isUnread ? Ink.honey.opacity(0.45) : (isWorking ? Ink.honey.opacity(0.35) : Ink.line))))
        .contentShape(RoundedRectangle(cornerRadius: 10))
        .onTapGesture { onSelectTask(item.id) }.handCursor()
        .contextMenu {
            Button("Follow up in composer") { s.toggleFollowUp(task: item) }
            Button("Listen") { s.speakTaskOutcome(item) }
            Button("Copy title") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(item.title, forType: .string)
            }
        }
    }

    private func railTab(_ title: String, count: Int, highlight: Bool = false, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title).font(Ink.metaFont(.medium))
                Text("\(count)").font(Ink.metaFont(.semibold))
                    .foregroundStyle(highlight ? Ink.onHoney : (active ? Ink.text : Ink.faint))
                    .padding(.horizontal, 5).padding(.vertical, 1)
                    .background(highlight ? Ink.honey : (active ? Ink.bg : Ink.hover), in: Capsule())
            }
            .foregroundStyle(active ? Ink.text : Ink.muted)
            .padding(.horizontal, 9).padding(.vertical, 5)
            .background(active ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(HandPlain()).handCursor()
    }
}

struct SubagentHistoryBody: View {
    let sub: SubagentItem
    @ObservedObject var s: IdeStore
    @Binding var opened: Set<Int>
    private enum Row: Identifiable { case msg(ChatEntry), steps(Int, [ChatEntry]); var id: Int { switch self { case .msg(let e): e.id; case .steps(let i, _): i } } }
    private var rows: [Row] {
        var out: [Row] = []
        for e in s.subagentLog {
            if e.who != "tool" { out.append(.msg(e)) }
            else if case .steps(let id, let list)? = out.last { out[out.count - 1] = .steps(id, list + [e]) }
            else { out.append(.steps(e.id, [e])) }
        }
        return out
    }
    @State private var visibleCount = 60
    var body: some View {
        if s.loadingSubagent {
            VStack(spacing: 8) { Spinner(); Text("Loading subagent history…").font(Ink.bodyFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if rows.isEmpty {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    Text(sub.prompt.isEmpty ? "No recorded messages for this subagent yet." : sub.prompt).font(Ink.bodyFont).foregroundStyle(Ink.muted).textSelection(.enabled)
                    if !sub.summary.isEmpty { Text(sub.summary).font(Ink.metaFont).foregroundStyle(Ink.text).textSelection(.enabled) }
                    if sub.isWorking { HStack(spacing: 6) { WorkingRing(size: 11); Text("Working…").font(Ink.metaFont).foregroundStyle(Ink.faint) } }
                }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
            }.scrollIndicators(.never).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            let list = rows, shown = list.count > visibleCount ? Array(list.suffix(visibleCount)) : list
            let tailStepsId: Int? = { if case .steps(let id, _)? = shown.last { return id }; return nil }()
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if shown.count < list.count {
                            Button("Show earlier steps (\(list.count - shown.count) more)") { visibleCount += 60 }.buttonStyle(Pill())
                        }
                        ForEach(shown) { row in
                            switch row {
                            case .msg(let e): MessageView(e: e, source: sub.name, openTask: { s.inspectedSubagent = nil; s.open(task: $0) }, quoteText: { _ in }).equatable()
                            case .steps(let id, let list): StepsView(steps: list, open: Binding(get: { opened.contains(id) }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                            }
                        }
                        if sub.isWorking { HStack(spacing: 6) { WorkingRing(size: 11); Text("Working…").font(Ink.metaFont).foregroundStyle(Ink.faint) } }
                        Color.clear.frame(height: 1).id("sub-bottom")
                    }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
                }.scrollIndicators(.never).frame(maxWidth: .infinity, maxHeight: .infinity)
                .onAppear { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: sub.id) { visibleCount = 60; opened.removeAll(); if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: s.subagentLog.last?.id) { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: s.subagentLog.count) { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

struct SubagentHistorySheet: View {
    let sub: SubagentItem
    @ObservedObject var s: IdeStore
    @State private var opened: Set<Int> = []
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(sub.name.isEmpty ? "Subagent" : sub.name).font(inter(15, .semibold)).lineLimit(1)
                if !sub.status.isEmpty { Tag(text: sub.status, color: sub.status == "done" ? Ink.good : Ink.honey, fill: sub.status == "done" ? Ink.goodBg : Ink.honeyBg) }
                let spec = [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " ")
                if !spec.isEmpty { Tag(text: spec) }
                Spacer()
                Button("Close") { s.inspectedSubagent = nil }.buttonStyle(Pill())
            }.padding(.horizontal, 18).padding(.vertical, 12)
            Hair()
            SubagentHistoryBody(sub: sub, s: s, opened: $opened)
        }.frame(minWidth: 640, minHeight: 500).background(Ink.bg)
    }
}

/// Keep unread replies and whatever you're currently reading visible in order so new turns never hide text mid-read.
struct WorkspaceReplies: View {
    let replies: [ChatEntry]
    var inlineDecision: TaskItem? = nil
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void
    @State private var showEarlier = false
    @State private var pinnedIds: Set<Int> = []

    var body: some View {
        let checkedId = s.task?.checkedLogId ?? 0
        let split = IdeStore.splitWorkspaceReplies(log: s.log, replies: replies, checkedLogId: checkedId, pinnedIds: pinnedIds)
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                ForEach(Array(split.visible.enumerated()), id: \.element.id) { idx, entry in
                    if idx > 0 { Hair() }
                    reply(entry)
                }
                if let dec = inlineDecision {
                    if !split.visible.isEmpty { Hair() }
                    ComposerDecisionCard(task: dec, selection: $s.selectedClarifyOption, inline: true).id("inline-decision")
                }
                if !split.earlier.isEmpty || s.hasOlder {
                    Hair()
                    Button {
                        showEarlier.toggle()
                        if showEarlier && split.earlier.isEmpty && s.hasOlder && !s.loadingOlder { s.loadOlder() }
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(Ink.muted)
                                .rotationEffect(.degrees(showEarlier ? 90 : 0))
                            Text("Earlier replies").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.muted)
                            if !split.earlier.isEmpty { Badge(count: split.earlier.count) }
                            Spacer()
                            Text(showEarlier ? "Hide" : "Show").font(Ink.metaFont).foregroundStyle(Ink.faint)
                        }
                        .padding(.vertical, 6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(HandPlain()).handCursor()
                    if showEarlier {
                        ForEach(split.earlier) { entry in
                            reply(entry)
                            Hair()
                        }
                        if s.hasOlder {
                            Button(s.loadingOlder ? "Loading…" : "Load earlier replies") { s.loadOlder() }
                                .buttonStyle(Pill()).disabled(s.loadingOlder)
                        }
                    }
                }
            }
            .frame(maxWidth: 760, alignment: .leading)
            .padding(.horizontal, 28).padding(.vertical, 24)
            .frame(maxWidth: .infinity)
        }
        .scrollIndicators(.never)
        .background(Ink.bg)
        .onAppear {
            for e in split.visible where e.id > 0 { pinnedIds.insert(e.id) }
        }
        .onChange(of: replies.map(\.id)) { _, _ in
            let next = IdeStore.splitWorkspaceReplies(log: s.log, replies: replies, checkedLogId: s.task?.checkedLogId ?? 0, pinnedIds: pinnedIds)
            for e in next.visible where e.id > 0 { pinnedIds.insert(e.id) }
        }
        .onChange(of: s.selectedChat) { _, _ in showEarlier = false; pinnedIds = [] }
        .onChange(of: s.task?.checkedLogId ?? 0) { oldVal, newVal in
            if newVal > oldVal { pinnedIds = pinnedIds.filter { $0 > newVal } }
        }
    }

    private func reply(_ entry: ChatEntry) -> some View {
        MessageView(e: entry, openTask: { s.open(task: $0) }, quoteText: onQuote).equatable()
    }
}

struct ObjectiveDashboardView: View {
    let t: TaskItem
    @State private var loading = true
    @State private var showSpinner = false
    @State private var showReplies = false
    @State private var liveExpanded = false
    @State private var viewFailed = ""
    @State private var viewAttempt = 0
    let onQuote: (String) -> Void
    var onPickElement: ((WorkspaceElementRef) -> Void)? = nil
    var onDropFile: ((URL) -> Void)? = nil
    @StateObject private var bridge = WorkspaceBridge()
    @ObservedObject var s: IdeStore

    static func isRedundantLiveLine(_ live: String, latest: String) -> Bool {
        let l = live.trimmingCharacters(in: .whitespacesAndNewlines)
        let r = latest.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !l.isEmpty, !r.isEmpty else { return false }
        if l == r { return true }
        let stem: String
        if l.hasSuffix("…") { stem = String(l.dropLast()).trimmingCharacters(in: .whitespacesAndNewlines) }
        else if l.hasSuffix("...") { stem = String(l.dropLast(3)).trimmingCharacters(in: .whitespacesAndNewlines) }
        else { stem = l }
        return stem.count >= 20 && r.hasPrefix(stem)
    }

    static func collapsedPreview(_ raw: String, limit: Int = 155) -> String {
        let flat = raw
            .components(separatedBy: .newlines)
            .map { line -> String in
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("#") {
                    return trimmed.drop(while: { $0 == "#" }).trimmingCharacters(in: .whitespaces)
                }
                return trimmed
            }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        guard flat.count > limit else { return flat }
        let prefix = String(flat.prefix(limit))
        if let sp = prefix.lastIndex(of: " "), prefix.distance(from: prefix.startIndex, to: sp) >= limit / 2 {
            return String(prefix[..<sp]).trimmingCharacters(in: .whitespacesAndNewlines) + "…"
        }
        return prefix.trimmingCharacters(in: .whitespacesAndNewlines) + "…"
    }

    private var liveLine: String {
        if t.status == "working", t.lastLogWho == "progress" { return s.activeChatStatus }
        return ""
    }
    var body: some View {
        let replies = s.workspaceReplies
        let fullOwnerPrompt = s.log.first(where: { $0.who.hasPrefix("owner") && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })?.text ?? ""
        let ownerPrompt = fullOwnerPrompt.count >= t.quote.count ? fullOwnerPrompt : t.quote
        let fallback = [t.status == "done" ? t.outcome : "", t.progress, t.outcome, ownerPrompt]
            .first { !$0.isEmpty && $0 != t.decisionPrompt && $0 != t.why } ?? ""
        let entries = replies.isEmpty && !fallback.isEmpty
            ? [ChatEntry(id: -1, who: fallback == ownerPrompt ? "owner" : "agent", text: fallback)] : replies
        let latest = entries.first?.text ?? ""
        VStack(spacing: 0) {
            if t.hasView {
                // Keep the HTML Workspace and Full Reply full-height inside a ZStack so neither ever crushes or clips the other.
                ZStack {
                    TaskDashboard(id: t.id, version: max(t.viewRev, 1), loading: $loading, bridge: bridge, onDropFile: onDropFile, onFailed: { viewFailed = $0 }).id(viewAttempt)
                        .background(Ink.bg).overlay { if showSpinner && viewFailed.isEmpty { Spinner() } }
                        .task(id: loading) { showSpinner = false; if loading { try? await Task.sleep(for: .milliseconds(150)); if !Task.isCancelled { showSpinner = true } } }
                        .opacity(showReplies || !viewFailed.isEmpty ? 0 : 1)
                        .allowsHitTesting(!showReplies && viewFailed.isEmpty)
                        .onAppear { bridge.onPickElement = onPickElement }
                        .onChange(of: t.id) { _, _ in bridge.onPickElement = onPickElement; showReplies = false; viewFailed = "" }
                    if !viewFailed.isEmpty && !showReplies {
                        VStack(spacing: 10) {
                            Text("Couldn’t load Workspace").font(inter(14.5, .semibold)).foregroundStyle(Ink.text)
                            Text(viewFailed).font(inter(12.5)).foregroundStyle(Ink.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
                            Button("Retry") { viewFailed = ""; loading = true; viewAttempt += 1 }.buttonStyle(Pill(primary: true))
                        }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
                    }
                    if showReplies {
                        WorkspaceReplies(replies: entries, s: s, onQuote: onQuote)
                            .frame(maxWidth: .infinity, maxHeight: .infinity)
                            .background(Ink.bg)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                Hair()
                let barLine = !liveLine.isEmpty && (!showReplies || !Self.isRedundantLiveLine(liveLine, latest: latest)) ? liveLine : (!showReplies ? latest : "")
                HStack(spacing: 10) {
                    if !latest.isEmpty {
                        Button { showReplies.toggle() } label: {
                            Label(showReplies ? "Back to Workspace" : "Full reply", systemImage: showReplies ? "chevron.left" : "text.bubble")
                        }.buttonStyle(Pill()).fixedSize()
                    }
                    if !showReplies && !barLine.isEmpty {
                        Button { showReplies = true } label: {
                            HStack(spacing: 6) {
                                Circle().fill(t.status == "done" ? Ink.good : Ink.honey).frame(width: 6.5, height: 6.5)
                                Text(Self.collapsedPreview(barLine, limit: 120))
                                    .font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.tail)
                            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor().help("Open full reply")
                    } else {
                        Spacer(minLength: 0)
                    }
                    if !bridge.diagErrors.isEmpty {
                        Button("Send \(bridge.diagErrors.count) errors to agent") { bridge.sendDiagToAgent(taskId: t.id) }
                            .buttonStyle(Pill()).fixedSize().help(bridge.latestErrorSummary)
                    }
                    if !showReplies {
                        Button { bridge.togglePoint() } label: {
                            Label(bridge.pointMode ? "Stop selecting" : "Select element", systemImage: "scope")
                        }.buttonStyle(Pill(primary: bridge.pointMode)).fixedSize().help("Select any element in the Workspace to embed it in the composer (or ⌥Click)")
                        Button { bridge.saveAsAddon(taskId: t.id, title: t.hiveTitle) } label: {
                            Label(bridge.publishingAddon ? "Saving…" : "Save as Add-on", systemImage: "square.and.arrow.down")
                        }.buttonStyle(Pill()).fixedSize().disabled(bridge.publishingAddon).help("Strip personal data and save this Workspace as a reusable Add-on")
                    }
                }.frame(maxWidth: 760).padding(.horizontal, 28).padding(.vertical, 7)
            } else {
                let inlineDec = TaskOutcomeWorkspaceView.inlineDecision(for: t, dashboard: s.dashboard, allTasks: s.tasks, answeredKey: s.answeredClarifyKey, pendingApprovals: s.approvals)
                if !latest.isEmpty || s.hasOlder || inlineDec != nil {
                    WorkspaceReplies(replies: entries, inlineDecision: inlineDec, s: s, onQuote: onQuote)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    VStack(spacing: 10) {
                        if s.loadingChat || t.status == "working" { Spinner() }
                        if !s.chatError.isEmpty {
                            Text(s.chatError).font(inter(13)).foregroundStyle(Ink.muted)
                            Button("Retry") { s.refreshChat() }.buttonStyle(Pill())
                        } else if !s.loadingChat && !t.workspaceDecision {
                            Text(t.status == "working" ? "Waiting for a reply…" : t.displayTitle).font(inter(15, .medium)).foregroundStyle(Ink.muted).textSelection(.enabled)
                            Button("Open Logs") { s.sessionTab = .activity; s.refreshChat() }.buttonStyle(Pill())
                        }
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            if !t.hasView && !liveLine.isEmpty && !Self.isRedundantLiveLine(liveLine, latest: latest) {
                HStack(alignment: .top, spacing: 9) {
                    Circle().fill(t.status == "done" ? Ink.good : Ink.honey).frame(width: 7, height: 7).padding(.top, 7)
                    SelectableText(text: liveExpanded ? liveLine : Self.collapsedPreview(liveLine, limit: 140), onQuote: onQuote)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if liveLine.count > 140 {
                        Button(liveExpanded ? "Less" : "Full") { liveExpanded.toggle() }
                            .buttonStyle(HandPlain()).handCursor()
                            .font(inter(11.5, .medium)).foregroundStyle(Ink.link)
                    }
                }.frame(maxWidth: 760, maxHeight: liveExpanded ? 240 : 48, alignment: .topLeading).clipped().padding(.horizontal, 28).padding(.vertical, 7)
            }
        }
    }
}

enum QuotePreviewFormat {
    static func middleEllipsis(_ raw: String, maxChars: Int = 34) -> String {
        let oneLine = raw.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        guard oneLine.count > maxChars, maxChars >= 10 else { return oneLine }
        let headLen = max(4, (maxChars - 3) / 2 + 1)
        let tailLen = max(4, maxChars - 3 - headLen)
        let head = String(oneLine.prefix(headLen)).trimmingCharacters(in: .whitespaces)
        let tail = String(oneLine.suffix(tailLen)).trimmingCharacters(in: .whitespaces)
        return "\(head) … \(tail)"
    }
}

