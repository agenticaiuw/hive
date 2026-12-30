import AppKit
import Foundation
import SwiftUI
import WebKit

private struct QuickBarWidgetView: NSViewRepresentable {
    let id: Int; let version: Int64; @Binding var loading: Bool; var onEmpty: (() -> Void)? = nil
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading) }
    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = MediaSupport.sharedMediaDataStore
        cfg.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { cfg.preferences.isElementFullscreenEnabled = true }
        cfg.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        cfg.userContentController.add(context.coordinator, name: "hive")
        cfg.userContentController.addUserScript(WKUserScript(source: MediaSupport.mediaScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .page))
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.navigationDelegate = context.coordinator; wv.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { wv.underPageBackgroundColor = NSColor(Ink.bg) }
        return wv
    }
    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.onEmpty = onEmpty
        context.coordinator.show(id, version, in: view)
    }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        coordinator.cancel(); view.stopLoading(); view.navigationDelegate = nil
        view.configuration.userContentController.removeAllUserScripts()
        view.configuration.userContentController.removeScriptMessageHandler(forName: "hive")
    }
    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", pendingDoc = Data(), docSeq = 0, taskId = 0, fetchTask: Task<Void, Never>?
        private let loading: Binding<Bool>
        var onEmpty: (() -> Void)?
        init(loading: Binding<Bool>) { self.loading = loading }
        func cancel() { shown = ""; fetchTask?.cancel(); fetchTask = nil }
        func show(_ id: Int, _ version: Int64, in view: WKWebView) {
            let key = "\(id).\(version)"; guard key != shown else { return }; shown = key; taskId = id
            fetchTask?.cancel(); loading.wrappedValue = true
            fetchTask = Task { [weak self, weak view] in
                guard let data = await IdeStore.shared.apiData("GET", "/api/tasks/\(id)/view?composer=1"), !Task.isCancelled, let self, let view, self.shown == key else {
                    await MainActor.run { [weak self] in self?.loading.wrappedValue = false; self?.onEmpty?() }; return
                }
                guard !data.isEmpty else { self.loading.wrappedValue = false; self.onEmpty?(); return }
                self.docSeq += 1
                let node = IdeStore.shared.node
                self.pendingDoc = MediaSupport.prepareMediaDoc(data, serverBase: node?.base ?? "", token: node?.token ?? "", appMode: false)
                if let url = URL(string: "hive-view://task/__doc/\(self.docSeq)") { view.load(URLRequest(url: url)) }
            }
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { loading.wrappedValue = false }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { loading.wrappedValue = false }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.name == "hive", let m = message.body as? [String: Any], taskId > 0 else { return }
            let type = (m["type"] as? String) ?? "action", body = (m["body"] as? [String: Any]) ?? m
            Task { _ = await IdeStore.shared.api("POST", "/api/tasks/\(self.taskId)/\(type == "state" ? "state" : "action")", body: body) }
        }
        func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
            guard let url = task.request.url else { task.didFailWithError(URLError(.badURL)); return }
            if url.path.hasPrefix("/__doc/") {
                let d = pendingDoc
                if let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/html; charset=utf-8", "Content-Length": "\(d.count)"]) {
                    task.didReceive(resp); task.didReceive(d); task.didFinish()
                }
                return
            }
            if url.path == "/inter.woff2", let u = Bundle.main.url(forResource: "inter", withExtension: "woff2"), let d = try? Data(contentsOf: u),
               let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "font/woff2", "Content-Length": "\(d.count)"]) {
                task.didReceive(resp); task.didReceive(d); task.didFinish(); return
            }
            if let resp = HTTPURLResponse(url: url, statusCode: 404, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/plain"]) {
                task.didReceive(resp); task.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
    }
}

struct QuickBarView: View {
    @ObservedObject var b: QuickBar
    @ObservedObject private var store = IdeStore.shared
    @ObservedObject private var wake = MacWakeWordListener.shared
    @State private var widgetLoading = false
    @State private var imeMarked = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Logo(size: 24)
                QuickBarInputEditor(
                    text: $b.text,
                    onEscape: { _ = b.handleEscapeOnly(local: true, timestamp: NSApp.currentEvent?.timestamp) },
                    onUserEdit: {
                        if VoiceEngine.shared.target == .quickBar, VoiceEngine.shared.isListening || VoiceEngine.shared.phase == .starting {
                            VoiceEngine.shared.cancel()
                        }
                    },
                    onBind: { b.textField = $0 },
                    onMarkedChange: { imeMarked = $0 },
                    submit: { b.send($0) },
                    attach: { b.queueInlineAttachment($0) }
                )
                .frame(height: 28)
                .overlay(alignment: .topLeading) {
                    if b.text.isEmpty && !imeMarked {
                        Text("Ask Hive anything…").font(inter(15.5)).foregroundStyle(Ink.faint).padding(.leading, 5).padding(.top, 2).allowsHitTesting(false)
                    }
                }
                IconButton(icon: "camera", help: "Take Screenshot", on: b.hasInlineAttachment) { b.captureScreen() }
                IconButton(icon: "waveform", help: wake.enabled ? "Wake word “Hive”: On (click to turn off)" : "Wake word “Hive”: Off (click to enable hands-free)", on: wake.enabled) { wake.setEnabled(!wake.enabled) }
                VoiceMic(target: .quickBar)
                if b.sending {
                    Spinner().padding(.horizontal, 6)
                } else {
                    let canSend = !b.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !b.pendingAttachments.isEmpty
                    Button { _ = b.send() } label: {
                        Image(systemName: "arrow.up").font(.system(size: 12, weight: .bold)).foregroundStyle(canSend ? Ink.onHoney : Ink.faint)
                            .frame(width: 28, height: 28).background(canSend ? Ink.honey : Ink.on, in: Circle())
                    }.buttonStyle(HandPlain()).disabled(!canSend).help("Send to Hive (↩)")
                }
                Button { b.hide() } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
            }.padding(.horizontal, 16).padding(.vertical, b.hasWidget ? 12 : 14)
            .onDrop(of: [.fileURL, .image, .png, .jpeg, .heic, .tiff, .item], isTargeted: nil) { providers in
                QuickBarAttachments.attachFromItemProviders(providers, attach: { b.queueInlineAttachment($0) }, failed: { b.reply = "Couldn’t read dropped file." })
            }
            if !b.pendingAttachments.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 6) {
                        ForEach(b.pendingAttachments) { item in
                            HStack(spacing: 5) {
                                Image(systemName: "paperclip").font(.system(size: 10.5, weight: .medium)).foregroundStyle(Ink.honey)
                                Text(item.url.lastPathComponent).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                                Button { b.removeAttachment(item.id) } label: {
                                    Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.muted)
                                }.buttonStyle(HandPlain()).help("Remove attachment")
                            }
                            .padding(.horizontal, 8).padding(.vertical, 4)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 7))
                        }
                    }.padding(.horizontal, 16).padding(.bottom, 10)
                }.scrollIndicators(.never)
            }
            VoiceStatus(target: .quickBar)
            if b.hasWidget {
                Hair()
                HStack(spacing: 8) {
                    if b.sending || widgetLoading { Spinner() }
                    Text(b.prompt.isEmpty ? "Interactive Widget" : b.prompt).font(inter(12, .medium)).foregroundStyle(Ink.muted).lineLimit(1)
                    Spacer(minLength: 4)
                    if !b.shareNote.isEmpty {
                        let fail = b.shareNote.contains("fail")
                        Text(b.shareNote).font(inter(11, .medium)).foregroundStyle(fail ? Ink.alert : Ink.good)
                            .padding(.horizontal, 8).padding(.vertical, 3).background(fail ? Ink.alertBg : Ink.goodBg, in: Capsule()).lineLimit(1)
                    } else {
                        Button { b.shareAddon() } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "square.and.arrow.up").font(.system(size: 10, weight: .semibold))
                                Text(b.sharing ? "Sharing…" : "Share Add-on").font(inter(11.5, .medium))
                            }.foregroundStyle(Ink.text).padding(.horizontal, 9).padding(.vertical, 4)
                                .background(Ink.hover, in: Capsule())
                        }.buttonStyle(HandPlain()).disabled(b.sharing).help("Strip PII & publish reusable Add-on")
                    }
                    Button { b.openTask(b.sessionId) } label: {
                        Text("Open in Hive ↗").font(inter(11.5, .semibold)).foregroundStyle(Ink.onHoney)
                            .padding(.horizontal, 10).padding(.vertical, 4).background(Ink.honey, in: Capsule())
                    }.buttonStyle(HandPlain())
                    Button("Clear") { b.clearReply() }.font(inter(11.5, .medium)).foregroundStyle(Ink.faint).buttonStyle(HandPlain())
                }.padding(.horizontal, 14).padding(.vertical, 8)
                Hair()
                QuickBarWidgetView(id: b.sessionId, version: b.viewRev, loading: $widgetLoading, onEmpty: { b.handleEmptyWidget() })
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Ink.bg)
            } else if b.sending || !b.reply.isEmpty || !b.tasks.isEmpty || b.sessionId > 0 {
                Hair()
                ViewThatFits(in: .vertical) {
                    answerBody.fixedSize(horizontal: false, vertical: true)
                    ScrollView { answerBody }.frame(height: 300).scrollIndicators(.never)
                }
            }
        }
        .frame(width: b.hasWidget ? 560 : 600, height: b.hasWidget ? 480 : nil)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Ink.strong))
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark)
        .onChange(of: b.reply) { _, _ in b.resize() }
        .onChange(of: b.viewRev) { _, _ in b.resize(animated: true) }
        .onChange(of: b.hasCustomView) { _, _ in b.resize(animated: true) }
        .onChange(of: store.tasks.first(where: { $0.id == b.sessionId })?.viewRev) { _, rev in
            if let rev, rev > b.viewRev, b.hasCustomView { b.viewRev = rev }
        }
        .onChange(of: b.tasks.count) { _, _ in b.resize() }
        .onChange(of: b.sending) { _, _ in b.resize() }
    }

    private var answerBody: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !b.prompt.isEmpty { Text("“\(b.prompt)”").font(inter(12.5)).foregroundStyle(Ink.faint).lineLimit(2) }
            if b.sending {
                HStack(spacing: 8) {
                    Spinner(); Text(b.liveStatus.isEmpty ? "Working in Hive…" : b.liveStatus).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(1)
                    Spacer()
                    if b.sessionId > 0 { Button("Open in Hive ↗") { b.openTask(b.sessionId) }.font(inter(12, .semibold)).foregroundStyle(Ink.honey).buttonStyle(HandPlain()) }
                }
            }
            if !b.reply.isEmpty { Text(QuickBar.inlineMarkdown(b.reply)).font(inter(14)).lineSpacing(3).textSelection(.enabled).tint(Ink.link) }
            if !b.sending && (b.sessionId > 0 || !b.reply.isEmpty) {
                HStack(spacing: 8) {
                    if b.sessionId > 0 {
                        Button { b.openTask(b.sessionId) } label: {
                            Text("Open in Hive ↗").font(inter(12, .semibold)).foregroundStyle(Ink.onHoney)
                                .padding(.horizontal, 11).padding(.vertical, 6).background(Ink.honey, in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Button("Clear") { b.clearReply() }.font(inter(12, .medium)).foregroundStyle(Ink.faint).buttonStyle(HandPlain())
                    Spacer()
                }.padding(.top, 2)
            }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
    }
}
