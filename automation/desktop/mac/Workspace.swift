import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
import WebKit
// MARK: - Workspace & Composer
struct Workspace: View {
    @ObservedObject var s: IdeStore
    @State private var files: [URL] = []
    @State private var quotes: [String] = []
    @State private var focusComposerToken = 0
    private func addQuote(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if !quotes.contains(trimmed) { quotes.append(trimmed) }
        focusComposerToken += 1
    }
    private func acceptDrop(_ providers: [NSItemProvider]) -> Bool {
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                _ = provider.loadObject(ofClass: URL.self) { url, _ in
                    do {
                        guard let url else { throw CocoaError(.fileReadUnknown) }
                        let saved = try ChatAttachments.copy(url)
                        DispatchQueue.main.async { files.append(saved) }
                    } catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped file" } }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    do {
                        guard let data else { throw CocoaError(.fileReadUnknown) }
                        let url = try ChatAttachments.save(data, extension: type.preferredFilenameExtension ?? "png")
                        DispatchQueue.main.async { files.append(url) }
                    } catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped picture" } }
                }
            }
        }; return true
    }

    var body: some View {
        VStack(spacing: 0) {
            if s.dashboard && !s.inFolder {
                if let t = s.task {
                    ObjectiveDashboardView(t: t, s: s).id(t.id)
                } else {
                    HomeView(s: s)
                }
            } else {
                ChatHistoryDropHost(s: s, onQuote: addQuote, attach: { files.append($0) }, failed: { s.statusNote = "Couldn't read dropped picture" })
            }
            if !s.onHome { Composer(s: s, files: $files, quotes: $quotes, focusToken: focusComposerToken) }
            if s.inFolder && s.showTerm { TerminalPane(s: s) }
        }.onDrop(of: [UTType.fileURL, .image], isTargeted: nil, perform: acceptDrop)
        .task(id: s.direct) { if s.direct { focusComposerToken += 1 } }
    }
}

// A task's live view: the agent's own HTML (Hive's Design Kit and SDK already lead it), shown locked down. Hive's token
// never enters the page: stored media and Hive's font load through `hive-view:`, which this app answers itself, and the
// page's controls talk back through the "hive" message handler. No other network, no navigation, nothing stored.
struct TaskDashboard: NSViewRepresentable {
    let id: Int
    let version: Int64
    @Binding var loading: Bool
    static let base = URL(string: "hive-view://task/")!
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob: hive-view:; media-src blob: hive-view:; font-src data: hive-view:; form-action 'none'\">"
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading) }
    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration(); config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        config.userContentController.add(context.coordinator, name: "hive")
        let view = WKWebView(frame: .zero, configuration: config); view.navigationDelegate = context.coordinator
        view.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { view.underPageBackgroundColor = NSColor(Ink.bg) }
        view.alphaValue = 0
        view.wantsLayer = true; view.layer?.cornerRadius = 16; view.layer?.masksToBounds = true
        return view
    }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.show(id, version, in: view) }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", html = Data(), task = 0
        private var navigation: WKNavigation?
        private var fetching = Set<ObjectIdentifier>()
        private let loading: Binding<Bool>
        init(loading: Binding<Bool>) { self.loading = loading }
        func show(_ id: Int, _ version: Int64, in view: WKWebView) {
            let key = "\(id).\(version)"; guard key != shown else { return }; shown = key; task = id
            Task {
                let result = await IdeStore.shared.apiData("GET", "/api/tasks/\(id)/view")
                guard key == shown else { return }
                guard let data = result else { loading.wrappedValue = false; return }
                guard data != html else { return }
                html = data; view.alphaValue = 0; loading.wrappedValue = true
                navigation = view.loadHTMLString(TaskDashboard.lock + String(decoding: data, as: UTF8.self), baseURL: TaskDashboard.base)
            }
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let m = message.body as? [String: Any], let type = m["type"] as? String else { return }
            IdeStore.shared.viewMessage(task, type, m["body"] as? [String: Any] ?? [:])
        }
        // Only Hive's stored files and font, fetched here with Hive's token; a video's range requests pass straight through.
        func webView(_ webView: WKWebView, start schemeTask: WKURLSchemeTask) {
            guard let url = schemeTask.request.url, url.path.hasPrefix("/api/files/") || url.path == "/inter.woff2", !url.path.contains(".."),
                  let node = IdeStore.shared.node, let source = URL(string: node.base + url.path) else { return schemeTask.didFailWithError(URLError(.fileDoesNotExist)) }
            var request = URLRequest(url: source); request.setValue("Bearer \(node.token)", forHTTPHeaderField: "Authorization")
            request.setValue(schemeTask.request.value(forHTTPHeaderField: "Range"), forHTTPHeaderField: "Range")
            let key = ObjectIdentifier(schemeTask); fetching.insert(key)
            Task {
                let got = try? await URLSession.shared.data(for: request)
                guard fetching.remove(key) != nil else { return }   // the page stopped waiting; answering now would throw
                guard let (data, response) = got, let http = response as? HTTPURLResponse,
                      let answer = HTTPURLResponse(url: url, statusCode: http.statusCode, httpVersion: nil, headerFields: http.allHeaderFields as? [String: String]) else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                schemeTask.didReceive(answer); schemeTask.didReceive(data); schemeTask.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop schemeTask: WKURLSchemeTask) { fetching.remove(ObjectIdentifier(schemeTask)) }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            if navigation === self.navigation { loading.wrappedValue = false }
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation else { return }
            loading.wrappedValue = false
            NSAnimationContext.runAnimationGroup { context in
                context.duration = 0.14
                webView.animator().alphaValue = 1
            }
        }
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            if action.navigationType == .linkActivated, ["http", "https"].contains(url.scheme ?? "") { NSWorkspace.shared.open(url) }
            return url.scheme == "about" || (url.scheme == TaskDashboard.base.scheme && url.path == "/") ? .allow : .cancel
        }
    }
}
struct ObjectiveDashboardView: View {
    let t: TaskItem
    @State private var loading = true
    @State private var showSpinner = false
    private var updates: [String] {
        var seen = Set([t.quote, t.why, t.need, t.needsSummary, t.progress, t.outcome, ""]), result: [String] = []
        for e in s.log.reversed() where ["progress", "agent", "done", "needs you", "hive"].contains(e.who) {
            let text = IdeStore.summary(e.text)
            if seen.insert(text).inserted { result.append(text) }
            if result.count == 5 { break }
        }
        return result
    }
    @ObservedObject var s: IdeStore
    var body: some View {
        let sessionTasks = s.sessions.first { $0.id == t.groupKey }?.tasks ?? [t]
        let latest = [t.status == "needs" ? t.needsSummary : "", t.outcome, t.progress, t.lastLog].first { !$0.isEmpty } ?? ""
        let proof = t.proofStrip
        PageColumn(maxWidth: t.hasView ? 1180 : 840) {
            Card {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Tag(text: t.harness).fixedSize()
                        if !t.device.isEmpty { Tag(text: t.device, color: Ink.text, fill: Ink.hover).fixedSize() }
                        if !t.project.isEmpty { Tag(text: t.project) }
                        TaskStatus(t: t)
                        Spacer()
                        Text("Updated \(IdeStore.ago(s.now, t.updated))").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    if t.hasView {
                        TaskDashboard(id: t.id, version: t.viewRev > 0 ? t.viewRev : t.updated, loading: $loading)
                            .background(Ink.bg)
                            .overlay { if showSpinner { Spinner() } }
                            .task(id: loading) {
                                showSpinner = false
                                if loading {
                                    try? await Task.sleep(for: .milliseconds(150))
                                    if !Task.isCancelled { showSpinner = true }
                                }
                            }
                            .containerRelativeFrame(.vertical) { height, _ in max(240, height - (proof.line.isEmpty ? 110 : 140)) }
                    } else {
                        Text(t.quote.isEmpty ? t.title : t.quote).font(inter(14.5)).lineSpacing(3).lineLimit(5).textSelection(.enabled)
                        if !latest.isEmpty { Text(latest).font(inter(13.5, .medium)).foregroundStyle(Ink.honey).lineLimit(4) }
                    }
                    if !proof.line.isEmpty {
                        Hair().padding(.top, 2)
                        HStack(spacing: 6) {
                            Text(proof.line).font(inter(12).monospacedDigit())
                                .foregroundStyle(t.checksFailed > 0 || t.toolErrors > 0 ? Ink.alert : Ink.muted)
                                .lineLimit(1).truncationMode(.tail)
                            Spacer(minLength: 0)
                        }.help(proof.help)
                    }
                }.padding(18)
            }
            if !sessionTasks.isEmpty {
                SectionLabel(text: "Session tasks", count: sessionTasks.count).padding(.leading, -6)
                Card {
                    ForEach(sessionTasks) { item in
                        let done = item.status == "done"
                        let detail = done && !item.outcome.isEmpty ? item.outcome : item.progress
                        HStack(spacing: 8) {
                            Button { s.settleTask(item.id) } label: {
                                Image(systemName: done ? "checkmark.circle.fill" : "circle").font(.system(size: 16))
                                    .foregroundStyle(done ? Ink.good : Ink.faint).frame(width: 24, height: 24).contentShape(Rectangle())
                            }.disabled(done).accessibilityLabel(done ? "Completed" : "Mark task #\(item.id) done")
                            Button { s.open(task: item.id) } label: {
                                HStack {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(item.title).font(inter(14, .medium)).foregroundStyle(done ? Ink.muted : Ink.text)
                                        if !detail.isEmpty && (item.id != t.id || t.hasView) { Text(detail).font(inter(12.5)).foregroundStyle(Ink.muted) }
                                    }.lineLimit(1)
                                    Spacer()
                                    Text("#\(item.id)").font(mono(11)).foregroundStyle(Ink.faint)
                                }.padding(.vertical, 9).contentShape(Rectangle())
                            }
                        }.buttonStyle(HandPlain()).padding(.horizontal, 10)
                            .background(item.id == t.id ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 12)).padding(3)
                    }
                }
            }
            if !t.hasView {
                HStack {
                    SectionLabel(text: "Recent updates").padding(.leading, -6)
                    Spacer()
                    Button("View full activity") { s.dashboard = false }.buttonStyle(HandPlain()).foregroundStyle(Ink.link).font(inter(12.5))
                }
                Card {
                    ForEach(updates.filter { $0 != latest }, id: \.self) { update in
                        Text(update).font(inter(13.5)).lineLimit(3).lineSpacing(2).textSelection(.enabled)
                            .padding(.horizontal, 16).padding(.vertical, 10)
                    }
                }
            }
        }
    }
}
final class ChatTextView: NSTextView {
    var submit: () -> Void = {}
    var attach: (URL) -> Void = { _ in }
    var attachmentError: () -> Void = {}

    private func accepts(_ pasteboard: NSPasteboard) -> Bool {
        pasteboard.canReadObject(forClasses: [NSFilePromiseReceiver.self, NSURL.self, NSImage.self], options: nil)
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        accepts(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender)
    }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        accepts(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender)
    }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool {
        accepts(sender.draggingPasteboard) || super.prepareForDragOperation(sender)
    }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let board = sender.draggingPasteboard
        do {
            if ChatAttachments.receivePromises(board, attach: { [weak self] in self?.attach($0) }, failed: { [weak self] in self?.attachmentError() }) {
                return true
            }
            if let urls = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty {
                for url in urls { attach(try ChatAttachments.copy(url)) }
                return true
            }
            if let image = NSImage(pasteboard: board), let tiff = image.tiffRepresentation,
               let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                attach(try ChatAttachments.save(png, extension: "png"))
                return true
            }
        } catch { attachmentError(); return false }
        return super.performDragOperation(sender)
    }
    override func becomeFirstResponder() -> Bool {
        ReplyTextView.active?.clearSelection()
        return super.becomeFirstResponder()
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 36 && !hasMarkedText() {
            if event.modifierFlags.contains(.shift) { insertNewline(nil) } else {
                submit()
                if !string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    inputContext?.discardMarkedText()
                    string = ""
                    setSelectedRange(NSRange(location: 0, length: 0))
                }
            }
            return
        }
        super.keyDown(with: event)
    }
}
struct ChatEditor: NSViewRepresentable {
    @Binding var text: String
    var focusToken = 0
    var fontSize: CGFloat = 15
    let submit: () -> Void
    let attach: (URL) -> Void
    let attachmentError: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(); let view = ChatTextView()
        view.isRichText = false; view.drawsBackground = false; view.font = .systemFont(ofSize: fontSize); view.textColor = .labelColor
        view.registerForDraggedTypes([.fileURL, .png, .tiff] + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.isVerticallyResizable = true; view.isHorizontallyResizable = false; view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true; view.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        view.setAccessibilityLabel("Message"); view.delegate = context.coordinator
        scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.documentView = view
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let view = scroll.documentView as? ChatTextView else { return }
        if view.string != text {
            view.inputContext?.discardMarkedText()
            view.string = text
            view.setSelectedRange(NSRange(location: text.utf16.count, length: 0))
        }
        if context.coordinator.lastFocusToken != focusToken {
            context.coordinator.lastFocusToken = focusToken
            DispatchQueue.main.async { view.window?.makeFirstResponder(view) }
        }
        view.submit = submit
        view.attach = attach
        view.attachmentError = attachmentError
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ChatEditor
        var lastFocusToken = 0
        init(_ parent: ChatEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) { if let view = notification.object as? NSTextView { parent.text = view.string } }
    }
}

struct Composer: View {
    @ObservedObject var s: IdeStore
    @Binding var files: [URL]
    @Binding var quotes: [String]
    var focusToken = 0
    @FocusState private var focus: Bool

    private var home: Bool { s.selectedChat == nil && s.runTarget == "all" && !s.direct }
    private var blank: Bool { s.input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private var prompt: String {
        if s.selectedChat != nil { return "Steer or reply…" }
        return s.inFolder ? "Ask or delegate in \(s.folderTitle)…" : "Ask or delegate anything…"
    }
    private var choices: [ProviderInfo] { if s.inFolder { return s.providers }; let ready = s.providers.filter(\.signedIn); return ready.isEmpty ? s.providers : ready }
    private var modelSummary: String {
        [s.currentProvider?.label, s.activeModel.isEmpty ? nil : s.activeModel, s.mode == "plan" ? "Plan" : nil].compactMap { $0 }.joined(separator: " · ")
    }
    static func effortLabel(_ id: String) -> String {
        switch id {
        case "low": return "Low"
        case "medium": return "Medium"
        case "high": return "High"
        case "xhigh": return "Extra high"
        case "max": return "Max"
        case "ultra": return "Ultra"
        default: return "Effort"
        }
    }
    static func modelOptionLabel(_ model: String, defaultModel: String) -> String {
        model == defaultModel && !defaultModel.isEmpty ? "\(model) (default)" : model
    }
    static func effortOptionLabel(_ id: String, defaultEffort: String) -> String {
        let label = effortLabel(id)
        return id == defaultEffort && !defaultEffort.isEmpty ? "\(label) (default)" : label
    }
    private var effortSummary: String { Self.effortLabel(s.activeEffort) }
    static func mergeRestoredDraft(_ failed: String, current: String) -> String {
        guard !failed.isEmpty else { return current }
        return current.isEmpty ? failed : "\(failed)\n\(current)"
    }
    static func formatMessage(draft: String, quotes: [String]) -> String {
        var sections: [String] = []
        for raw in quotes {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            sections.append(trimmed.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n"))
        }
        let body = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !body.isEmpty { sections.append(body) }
        return sections.joined(separator: "\n\n")
    }
    static func extractQuote(_ part: String) -> String? {
        let lines = part.components(separatedBy: "\n")
        guard !lines.isEmpty, lines.allSatisfy({ $0 == ">" || $0.hasPrefix("> ") }) else { return nil }
        return lines.map { $0.hasPrefix("> ") ? String($0.dropFirst(2)) : "" }.joined(separator: "\n")
    }
    private func send() {
        guard !blank else { return }
        let text = s.input, batch = files, sentQuotes = quotes
        let composed = Self.formatMessage(draft: text, quotes: sentQuotes)
        s.input = ""
        files.removeAll { batch.contains($0) }
        quotes.removeAll { sentQuotes.contains($0) }
        Task {
            if !(await s.send(composed, files: batch)) {
                s.input = Self.mergeRestoredDraft(text, current: s.input)
                files.insert(contentsOf: batch.filter { !files.contains($0) }, at: 0)
                quotes.insert(contentsOf: sentQuotes.filter { !quotes.contains($0) }, at: 0)
            }
        }
    }
    private func chooseFiles() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = false; panel.allowsMultipleSelection = true
        panel.begin { response in if response == .OK { files.append(contentsOf: panel.urls) } }
    }

    var body: some View {
        VStack(spacing: 8) {
            // On Hive's own chat, whatever is waiting on you sits right above the box: one click to answer it.
            if home && !s.dashboard {
                ForEach(s.sessions.map(\.focus).filter { $0.status == "needs" }.prefix(2)) { t in
                    Button { s.open(task: t.id) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack { Tag(text: t.harness); Text(t.title).font(inter(13.5, .semibold)).lineLimit(1) }
                            Text(t.needsSummary.isEmpty ? "Needs you" : t.needsSummary).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(3).multilineTextAlignment(.leading)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                        .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.alertLine)).contentShape(Rectangle())
                    }.buttonStyle(HandPlain())
                }
            } else if let t = s.task, t.status == "needs", !t.needsSummary.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    if !t.why.isEmpty { Text(t.why).font(inter(13.5, .medium)).foregroundStyle(Ink.text).lineSpacing(3) }
                    if !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24))) {
                        Text(t.need).font(inter(13)).foregroundStyle(t.why.isEmpty ? Ink.text : Ink.muted).lineSpacing(3)
                    }
                }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                    .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.alertLine))
            }
            VoiceStatus(target: .composer)
            VStack(spacing: 4) {
                if !quotes.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(quotes.enumerated()), id: \.offset) { i, quote in
                            HStack(alignment: .top, spacing: 8) {
                                RoundedRectangle(cornerRadius: 1.5).fill(Ink.honey).frame(width: 3)
                                Text(quote).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(3)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                Button { quotes.remove(at: i) } label: {
                                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                                }.buttonStyle(HandPlain()).help("Remove quote")
                            }
                            .padding(.horizontal, 10).padding(.vertical, 7)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 10))
                        }
                    }.padding(.bottom, 4)
                }
                if !files.isEmpty {
                    ScrollView(.horizontal) { HStack { ForEach(Array(files.enumerated()), id: \.offset) { i, url in
                        HStack(alignment: .top) { AttachmentPreview(path: url.path, compact: true); Button { files.remove(at: i) } label: { Image(systemName: "xmark") }.buttonStyle(HandPlain()).help("Remove attachment") }.padding(6).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
                    } } }
                }
                ChatEditor(text: $s.input, focusToken: focusToken, submit: send, attach: { files.append($0) }, attachmentError: { s.statusNote = "Couldn't read dropped picture" }).frame(height: 74).overlay(alignment: .topLeading) { if s.input.isEmpty { Text(prompt).font(inter(15)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false) } }
                HStack(spacing: 10) {
                    Button(action: chooseFiles) { Image(systemName: "paperclip") }.buttonStyle(HandPlain()).help("Attach pictures or files")
                    VoiceMic(target: .composer)
                    folderPill
                    modelMenu
                    effortMenu
                    Spacer()
                    Button(action: send) {
                        Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.faint : Ink.onHoney)
                            .frame(width: 30, height: 30).background(blank ? Ink.on : Ink.honey, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(blank).help("Send")
                }
            }
            .padding(.leading, 16).padding(.trailing, 9).padding(.top, 13).padding(.bottom, 9)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 22)).overlay(RoundedRectangle(cornerRadius: 22).strokeBorder(Ink.strong))
        }
        .frame(maxWidth: 760).padding(.horizontal, 28).padding(.bottom, 20).frame(maxWidth: .infinity)
        .onAppear { focus = true }.onChange(of: s.selectedChat) { _, _ in focus = true }
    }

    // Optional folder attachment right on the unified Home composer (defaults to no folder; attaching one runs directly in that repo).
    @ViewBuilder private var folderPill: some View {
        let starting = s.selectedChat == nil
        let folder = s.inFolder ? s.activeCwd : s.task.flatMap { t in s.projects.first { $0.slug == t.project }?.path } ?? ""
        let path = (folder as NSString).abbreviatingWithTildeInPath
        if starting || !folder.isEmpty {
            HStack(spacing: 6) {
                Button { if starting { s.addProjectFolder() } } label: {
                    HStack(spacing: 5) {
                        Image(systemName: folder.isEmpty ? "plus" : "folder").font(.system(size: 11, weight: .semibold))
                        Text(folder.isEmpty ? "Folder" : path.count > 38 ? "\(path.prefix(12))…\(path.suffix(24))" : path).font(inter(12.5)).lineLimit(1)
                    }.contentShape(Rectangle())
                }.buttonStyle(HandPlain()).disabled(!starting).help(starting ? "Attach a folder for direct coding" : folder)
                if starting && !folder.isEmpty {
                    Button { s.openHive() } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Detach folder")
                }
            }
            .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 26)
            .background(Ink.hover, in: Capsule())
        }
    }

    private var modelMenu: some View {
        Menu {
            Picker("AI", selection: $s.provider) { ForEach(choices) { Text($0.label).tag($0.id) } }.pickerStyle(.inline).disabled((s.selectedChat ?? 0) < 0)
            Picker("Model", selection: Binding(get: { s.activeModel }, set: { s.model = ($0 == s.defaultModel ? "" : $0) })) {
                if s.modelChoices.isEmpty { Text("Loading models…").tag("") }
                ForEach(s.modelChoices, id: \.self) { m in
                    Text(Self.modelOptionLabel(m, defaultModel: s.defaultModel)).tag(m)
                }
            }.pickerStyle(.inline)
            if s.inFolder, let f = s.selectedFile ?? s.selectedChange { Divider(); Button("Mention \((f as NSString).lastPathComponent)") { s.input += (s.input.isEmpty ? "" : " ") + "@\(f) " } }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 12, weight: .medium))
                if !modelSummary.isEmpty { Text(modelSummary).font(inter(12.5)) }
            }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor().help("AI and model")
    }

    private var effortMenu: some View {
        Menu {
            Picker("Effort", selection: Binding(get: { s.activeEffort.isEmpty ? "default" : s.activeEffort }, set: { s.effort = ($0 == s.defaultEffort ? "default" : $0) })) {
                if s.defaultEffort.isEmpty { Text("Default").tag("default") }
                ForEach(["low", "medium", "high", "xhigh", "max", "ultra"], id: \.self) { id in
                    Text(Self.effortOptionLabel(id, defaultEffort: s.defaultEffort)).tag(id)
                }
            }.pickerStyle(.inline)
        } label: {
            HStack(spacing: 4) {
                Image(systemName: "gauge.medium").font(.system(size: 12, weight: .medium))
                Text(effortSummary).font(inter(12.5))
            }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor().help("Reasoning effort")
    }
}
// MARK: - Folder tools (only when working in a folder, and only when opened)

struct FolderPane: View {
    @ObservedObject var s: IdeStore

    private func tab(_ title: String, _ i: Int) -> some View { tabButton(title, on: s.rightTab == i) { s.rightTab = i } }
    private func tone(_ line: Substring) -> Color {
        if ["@@", "+++", "---", "diff ", "index "].contains(where: line.hasPrefix) { return Ink.faint }
        return line.hasPrefix("+") ? Ink.good : line.hasPrefix("-") ? Ink.alert : Ink.muted
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 2) {
                tab(s.gitChanges.isEmpty ? "Changes" : "Changes \(s.gitChanges.count)", 0); tab("Files", 1)
                Spacer()
                Menu {
                    Button("Pull") { s.runGit("pull") }; Button("Push") { s.runGit("push") }; Button("Open pull request") { s.runGit("pr") }
                    Divider(); Button("Switch branch…") { s.branchInput = ""; s.showBranchSheet = true }
                } label: {
                    HStack(spacing: 5) { Image(systemName: "arrow.triangle.branch").font(.system(size: 11.5, weight: .medium)); Text(s.gitBranch.isEmpty ? "Branch" : s.gitBranch).font(inter(12.5)).lineLimit(1) }
                        .foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
                }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
            }.padding(.horizontal, 12).frame(height: 44)
            if s.rightTab == 0 { changes } else { files }
        }.background(Ink.side)
    }

    @ViewBuilder private var changes: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(s.gitChanges, id: \.1) { kind, path in
                    HStack(spacing: 8) {
                        Text(kind == "??" ? "A" : kind).font(mono(11.5)).foregroundStyle(kind.contains("D") ? Ink.alert : kind == "??" || kind.contains("A") ? Ink.good : Ink.honey).frame(width: 16)
                        Text(path).font(inter(13)).lineLimit(1).truncationMode(.head)
                        Spacer(minLength: 4)
                        if s.selectedChange == path { IconButton(icon: "arrow.uturn.backward", help: "Discard this change") { s.runGit("revert", arg: path); s.selectedChange = nil } }
                    }
                    .padding(.horizontal, 10).frame(height: 32).background(s.selectedChange == path ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                    .onTapGesture { s.selectedChange = path; s.refreshWorkspace() }.handCursor()
                }
            }.padding(.horizontal, 8)
        }.frame(maxHeight: 190)
        Hair()
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(Array(s.diffText.split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, line in
                    Text(line).font(mono(11.5)).foregroundStyle(tone(line)).frame(maxWidth: .infinity, alignment: .leading)
                }
            }.padding(12).textSelection(.enabled)
        }.frame(maxHeight: .infinity)
        Hair()
        HStack(spacing: 8) {
            Field(prompt: "What changed?", text: $s.commitMsg) { commit() }
            Button("Commit") { commit() }.buttonStyle(Pill(primary: true))
        }.padding(12)
    }
    private func commit() { s.runGit("commit", arg: s.commitMsg); s.commitMsg = "" }

    @ViewBuilder private var files: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 1) {
                ForEach(s.files, id: \.self) { f in
                    Text(f).font(inter(13)).lineLimit(1).truncationMode(.head).frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 10).frame(height: 30).background(s.selectedFile == f ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                        .onTapGesture { s.openFile(f) }.handCursor()
                }
            }.padding(.horizontal, 8)
        }.frame(maxHeight: s.selectedFile == nil ? .infinity : 220)
        if s.selectedFile != nil {
            Hair()
            ScrollView { Text(s.filePreview).font(mono(11.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(12) }.frame(maxHeight: .infinity)
        }
    }
}

struct TerminalPane: View {
    @ObservedObject var s: IdeStore
    @FocusState private var focus: Bool
    var body: some View {
        VStack(spacing: 0) {
            Hair()
            ScrollView { Text(s.termLog).font(mono()).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 18).padding(.top, 12) }
                .defaultScrollAnchor(.bottom).frame(height: 150)
            HStack(spacing: 8) {
                Text("$").font(mono(12.5)).foregroundStyle(Ink.honey)
                TextField("", text: $s.termInput).textFieldStyle(.plain).font(mono(12.5)).focused($focus).onSubmit { s.runTerminalCommand() }
            }.padding(.horizontal, 18).padding(.vertical, 11)
        }.background(Ink.side).onAppear { focus = true }
    }
}

struct BranchSheet: View {
    @ObservedObject var s: IdeStore
    private func go(create: Bool) {
        let b = s.branchInput.trimmingCharacters(in: .whitespaces)
        if !b.isEmpty { s.runGit("checkout", arg: b, create: create) }
        s.showBranchSheet = false
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Switch branch").font(inter(16, .semibold))
            Field(prompt: "Branch name", text: $s.branchInput) { go(create: false) }.frame(width: 320)
            HStack(spacing: 8) {
                Button("Cancel") { s.showBranchSheet = false }.buttonStyle(Pill())
                Spacer()
                Button("New branch") { go(create: true) }.buttonStyle(Pill())
                Button("Switch") { go(create: false) }.buttonStyle(Pill(primary: true))
            }
        }.padding(22).background(Ink.bg).foregroundStyle(Ink.text).preferredColorScheme(.dark)
    }
}
