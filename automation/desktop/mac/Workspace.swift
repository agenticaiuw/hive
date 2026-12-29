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
        if tag.lowercased() == "img" || selector.lowercased() == "img" {
            let title = label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Image" : label.trimmingCharacters(in: .whitespacesAndNewlines)
            let src = frameHref.trimmingCharacters(in: .whitespacesAndNewlines)
            return "> [Selected image: `\(title)`\(src.isEmpty ? "" : " (\(src))")]"
        }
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

struct SelectableDiffTextView: NSViewRepresentable {
    let lines: [String]
    let onQuote: (String) -> Void
    private static let monoFont = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> ReplyTextView {
        let view = ReplyTextView(frame: .zero)
        view.isEditable = false; view.isSelectable = true; view.drawsBackground = false
        view.textContainerInset = NSSize(width: 12, height: 6); view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = false
        view.isVerticallyResizable = false; view.isHorizontallyResizable = false
        view.delegate = context.coordinator; apply(view); return view
    }
    func updateNSView(_ view: ReplyTextView, context: Context) {
        view.onQuote = onQuote; view.wraps = false
        let joined = lines.joined(separator: "\n")
        if view.sourceText != joined { apply(view) }
    }
    private func apply(_ view: ReplyTextView) {
        let joined = lines.joined(separator: "\n")
        view.sourceText = joined; view.isCode = true; view.wraps = false
        let doc = NSMutableAttributedString()
        let ps = NSMutableParagraphStyle(); ps.lineSpacing = 3
        for (idx, line) in lines.enumerated() {
            let isAdd = line.hasPrefix("+") && !line.hasPrefix("+++")
            let isDel = line.hasPrefix("-") && !line.hasPrefix("---")
            let isHunk = line.hasPrefix("@@")
            var attrs: [NSAttributedString.Key: Any] = [
                .font: Self.monoFont,
                .foregroundColor: NSColor(isAdd ? Ink.good : (isDel ? Ink.alert : (isHunk ? Ink.honey : Ink.muted))),
                .paragraphStyle: ps,
            ]
            if isAdd { attrs[.backgroundColor] = NSColor(Ink.goodBg.opacity(0.45)) }
            else if isDel { attrs[.backgroundColor] = NSColor(Ink.alertBg.opacity(0.55)) }
            let txt = (line.isEmpty ? " " : line) + (idx + 1 < lines.count ? "\n" : "")
            doc.append(NSAttributedString(string: txt, attributes: attrs))
        }
        view.textStorage?.setAttributedString(doc)
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ReplyTextView, context: Context) -> CGSize? {
        guard let lm = nsView.layoutManager, let tc = nsView.textContainer else { return nil }
        tc.containerSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        lm.ensureLayout(for: tc)
        let used = lm.usedRect(for: tc)
        let minW = (proposal.width?.isFinite == true) ? max(240, proposal.width!) : 240
        return CGSize(width: max(minW, ceil(used.width) + 28), height: max(22, ceil(used.height) + 14))
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? ReplyTextView else { return }
            let snippet = view.selectedSnippet
            if snippet.isEmpty {
                QuoteFloatingPanel.shared.hide(ifOwner: view)
                if ReplyTextView.active === view { ReplyTextView.active = nil }
            } else {
                if ReplyTextView.active !== view { ReplyTextView.active?.clearSelection() }
                ReplyTextView.active = view
                QuoteFloatingPanel.shared.show(for: view, snippet: snippet)
            }
        }
    }
}

struct TaskDashboard: NSViewRepresentable {
    let id: Int; let version: Int64; var customPath: String? = nil; @Binding var loading: Bool; var bridge: WorkspaceBridge? = nil; var selectMode: Bool = false; var onQuote: ((String) -> Void)? = nil; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var onExitSelectMode: (() -> Void)? = nil; var onDropFile: ((URL) -> Void)? = nil; var onEmpty: (() -> Void)? = nil; var onFailed: ((String) -> Void)? = nil
    static let base = URL(string: "hive-view://task/")!
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    static let appLock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: https: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: https: wss: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()
    private static let keyedFileRegex = try? NSRegularExpression(pattern: #"^/api/files/[0-9a-fA-F]{64}/.+?"#)
    private static let mediaAttrRegex = try? NSRegularExpression(pattern: #"(?i)\b(src|poster|href)\s*=\s*(["'])(/api/files/[^"']*)\2"#)
    nonisolated private static let mediaTagRegex = try? NSRegularExpression(pattern: #"(?is)<(video|audio)(?=[\s>/])([^>]*)>"#)
    nonisolated private static let preloadAttrRegex = try? NSRegularExpression(pattern: #"(?is)(?:^|\s)\bpreload(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?(?=$|\s)"#)
    /// Upgrade `<video>`/`<audio>` tags to `preload="auto"` (+ `playsinline` on `<video>`) so WebKit builds the
    /// AudioRenderPipeline/AudioQueue before the user clicks Play instead of racing cold session arbitration inside play().
    nonisolated static func normalizeMediaHTML(_ html: String) -> String {
        guard let re = mediaTagRegex else { return html }
        let out = NSMutableString(string: html)
        for m in re.matches(in: html, range: NSRange(location: 0, length: out.length)).reversed() {
            let tag = out.substring(with: m.range(at: 1))
            var attrs = out.substring(with: m.range(at: 2))
            let selfClosed = attrs.hasSuffix("/")
            if selfClosed { attrs.removeLast() }
            if let pm = preloadAttrRegex?.firstMatch(in: attrs, range: NSRange(attrs.startIndex..., in: attrs)) {
                var val = ""
                for gi in 1...3 {
                    if let r = Range(pm.range(at: gi), in: attrs) { val = String(attrs[r]).trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); break }
                }
                if val.isEmpty || val == "metadata" || val == "none", let fullR = Range(pm.range, in: attrs) {
                    let lead = attrs[fullR].first?.isWhitespace == true ? " " : ""
                    attrs.replaceSubrange(fullR, with: "\(lead)preload=\"auto\"")
                }
            } else {
                attrs += " preload=\"auto\""
            }
            if tag.lowercased() == "video" && attrs.range(of: #"(?is)\bplaysinline\b"#, options: .regularExpression) == nil {
                attrs += " playsinline"
            }
            out.replaceCharacters(in: m.range, with: "<\(tag)\(attrs)\(selfClosed ? "/" : "")>")
        }
        return out as String
    }
    /// Extract exact `scheme://host[:port]` origin from `serverBase` (never wildcards or arbitrary hosts).
    private static func exactOrigin(from serverBase: String) -> String {
        guard let comps = URLComponents(string: serverBase.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = comps.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = comps.host, !host.isEmpty else { return "" }
        let hostFmt = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
        if let port = comps.port { return "\(scheme)://\(hostFmt):\(port)" }
        return "\(scheme)://\(hostFmt)"
    }
    /// Rewrite relative `/api/files/...` media/links to direct server URLs so AVFoundation can stream
    /// `<video>`/`<audio>` natively over HTTP/HTTPS Range/206 instead of failing on `hive-view://`.
    static func prepareMediaDoc(_ raw: Data, serverBase: String, token: String, appMode: Bool) -> Data {
        var csp = appMode ? appLock : lock
        let cleanBase = serverBase.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let origin = exactOrigin(from: cleanBase)
        if !origin.isEmpty {
            let allowFiles = "\(origin)/api/files/"
            for directive in ["frame-src hive-view:", "img-src data: blob: https: hive-view:", "img-src data: blob: hive-view:", "media-src data: blob: https: hive-view:", "media-src data: blob: hive-view:"] {
                if csp.contains(directive) {
                    csp = csp.replacingOccurrences(of: directive, with: "\(directive) \(allowFiles)")
                }
            }
        }
        guard var html = String(data: raw, encoding: .utf8) else {
            return Data(csp.utf8) + raw
        }
        html = normalizeMediaHTML(html)
        if !cleanBase.isEmpty, let attrRe = mediaAttrRegex {
            let matches = attrRe.matches(in: html, range: NSRange(html.startIndex..., in: html))
            for m in matches.reversed() {
                guard let pathR = Range(m.range(at: 3), in: html) else { continue }
                let rawPath = String(html[pathR])
                let hasFileKey = keyedFileRegex?.firstMatch(in: rawPath, range: NSRange(rawPath.startIndex..., in: rawPath)) != nil
                let replacement: String?
                if hasFileKey {
                    replacement = "\(cleanBase)\(rawPath)"
                } else {
                    replacement = IdeStore.serverFileURL(for: rawPath, base: cleanBase, token: token)?.absoluteString
                }
                if let replacement {
                    html.replaceSubrange(pathR, with: replacement)
                }
            }
        }
        return Data((csp + html).utf8)
    }
    // .page world (.atDocumentEnd, all frames): ensure dynamic/unrewritten <video>/<audio> elements initialize their audio pipeline upfront.
    static let mediaScript = #"""
    (()=>{if(window.__hiveMediaReady)return;window.__hiveMediaReady=1;const prime=el=>{if(!el||el.nodeType!==1)return;const t=el.tagName;if(t!=='VIDEO'&&t!=='AUDIO'){el.querySelectorAll?.('video,audio').forEach(prime);return;}const p=(el.getAttribute('preload')||'').toLowerCase();if(!p||p==='metadata'||p==='none'){el.setAttribute('preload','auto');el.preload='auto';if(el.readyState===0&&el.networkState===0&&(el.currentSrc||el.getAttribute('src')||el.querySelector('source')))try{el.load();}catch{}}if(t==='VIDEO'&&!el.hasAttribute('playsinline')){el.setAttribute('playsinline','');el.playsInline=true;}};const run=()=>document.querySelectorAll('video,audio').forEach(prime);if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',run,{once:true});else run();new MutationObserver(ms=>{for(const m of ms)for(const n of m.addedNodes)prime(n);}).observe(document.documentElement||document,{childList:true,subtree:true});document.addEventListener('play',e=>{const el=e.target;if(!el||(el.tagName!=='VIDEO'&&el.tagName!=='AUDIO'))return;if((el.getAttribute('preload')||'').toLowerCase()!=='auto'){el.setAttribute('preload','auto');el.preload='auto';}},true);})();
    """#
    // .page world (.atDocumentStart, all frames): 50-event ring buffer capturing console.error, window.onerror, unhandledrejection, failed fetch (>=400/throw), and WebSocket errors on local/hive-view origins.
    static let diagScript = #"""
    (()=>{const h=location.hostname,ok=location.protocol==='hive-view:'||h==='127.0.0.1'||h==='localhost'||h==='[::1]';if(!ok||window.__hiveDiagOn)return;window.__hiveDiagOn=1;const buf=window.__hiveDiag=[];const fmt=a=>{if(a instanceof Error)return a.stack||a.message;if(a&&typeof a==='object'){try{return JSON.stringify(a);}catch{}}return String(a);};const push=(kind,msg)=>{const m=String(msg||'').replace(/\s+/g,' ').trim().slice(0,280);if(!m)return;const ev={kind,msg:m,href:location.href,at:Date.now()};buf.push(ev);if(buf.length>50)buf.shift();try{window.webkit?.messageHandlers?.hiveDiag?.postMessage({count:buf.length,event:ev});}catch{}};const ce=console.error;if(typeof ce==='function')console.error=function(...a){try{push('console.error',a.map(fmt).join(' '));}catch{}return ce.apply(this,a);};addEventListener('error',e=>{const m=e.message||(e.target&&(e.target.src||e.target.href)?'Failed to load '+(e.target.src||e.target.href):'');if(m)push('error',m+(e.filename?' ('+e.filename.split('/').pop()+':'+e.lineno+')':''));},true);addEventListener('unhandledrejection',e=>push('unhandledrejection',fmt(e.reason)));const of=window.fetch;if(typeof of==='function')window.fetch=function(inp,init){const u=typeof inp==='string'?inp:(inp&&inp.url)||'',m=(init&&init.method)||(inp&&inp.method)||'GET';return of.apply(this,arguments).then(r=>{if(r&&r.status>=400)push('fetch',m+' '+u+' -> '+r.status);return r;},err=>{push('fetch',m+' '+u+' -> '+fmt(err));throw err;});};const OW=window.WebSocket;if(typeof OW==='function'){class HWS extends OW{constructor(u,p){super(...arguments);this.addEventListener('error',()=>push('websocket','WebSocket error: '+u));}}window.WebSocket=HWS;}})();
    """#
    // .defaultClient world (.atDocumentEnd, all frames): bridge text selection + ⌘E inside WKWebView (outcome_html / dashboards) to QuoteFloatingPanel.
    static let outcomeSelectionScript = #"""
    (()=>{if(window.__hiveOutSelOn)return;window.__hiveOutSelOn=1;const post=m=>{try{window.webkit?.messageHandlers?.hiveOutcomeSelect?.postMessage(m);}catch{}};let lastSig='';const emit=()=>{const sel=window.getSelection();if(!sel||sel.isCollapsed||!sel.rangeCount){if(lastSig){lastSig='';post({kind:'clear'});}return;}const anc=sel.anchorNode&&sel.anchorNode.nodeType===1?sel.anchorNode:sel.anchorNode?.parentElement;if(anc?.closest?.('input,textarea,[contenteditable="true"],#hive-pt-host')){if(lastSig){lastSig='';post({kind:'clear'});}return;}const text=sel.toString().trim().slice(0,4000);const r=sel.getRangeAt(0).getBoundingClientRect();if(!text||!r||(!r.width&&!r.height)){if(lastSig){lastSig='';post({kind:'clear'});}return;}const rect={x:Math.round(r.left),y:Math.round(r.top),w:Math.round(r.width),h:Math.round(r.height)};const sig=text.length+':'+rect.x+','+rect.y+','+rect.w+','+rect.h+':'+text.slice(0,32);if(sig===lastSig)return;lastSig=sig;post({kind:'selection',text,rect,frameHref:location.href});};document.addEventListener('selectionchange',emit);addEventListener('mouseup',()=>setTimeout(emit,0),true);addEventListener('keyup',emit,true);addEventListener('scroll',()=>{if(lastSig)emit();},true);addEventListener('blur',()=>{if(lastSig){lastSig='';post({kind:'clear'});}});addEventListener('keydown',e=>{if((e.metaKey||e.ctrlKey)&&!e.shiftKey&&e.key.toLowerCase()==='e'){const sel=window.getSelection(),text=sel&&!sel.isCollapsed?sel.toString().trim().slice(0,4000):'';if(text){e.preventDefault();post({kind:'quote',text});try{sel.removeAllRanges();}catch{}lastSig='';}}},true);})();
    """#
    // .defaultClient world (.atDocumentEnd, all frames): isolated Shadow DOM ⌖ Point-to-Edit element highlighter that embeds the clicked element inline into the main composer textbox (like @Quote).
    static let pointScript = #"""
    (()=>{if(window.__hivePtOn)return;window.__hivePtOn=1;let on=false,root=null,box=null,tag=null;const post=m=>{try{window.webkit?.messageHandlers?.hivePoint?.postMessage(m);}catch{}};window.__hiveFrameOffset=href=>{const fs=[...document.querySelectorAll('iframe')];const f=fs.find(x=>href&&x.src&&(x.src===href||href.startsWith(x.src)))||fs.find(x=>x.getBoundingClientRect().width>40);if(!f)return[0,0];const r=f.getBoundingClientRect();return[Math.round(r.left),Math.round(r.top)];};const sel=el=>{if(!el||el.nodeType!==1)return'';if(el.id&&/^[A-Za-z_][\w-]*$/.test(el.id))return'#'+el.id;const out=[];for(let c=el;c&&c.nodeType===1&&c!==document.body&&c!==document.documentElement&&out.length<4;c=c.parentElement){if(c.id&&/^[A-Za-z_][\w-]*$/.test(c.id)){out.unshift('#'+c.id);break;}let s=c.tagName.toLowerCase();const cl=typeof c.className==='string'?c.className.trim().split(/\s+/).find(x=>/^[a-z][\w-]{1,22}$/i.test(x)):'';if(cl)s+='.'+cl;const sibs=c.parentElement?[...c.parentElement.children].filter(x=>x.tagName===c.tagName):[];if(sibs.length>1)s+=':nth-of-type('+(sibs.indexOf(c)+1)+')';out.unshift(s);}return out.join(' > ')||el.tagName.toLowerCase();};const lbl=el=>{const tg=el.tagName.toLowerCase();if(tg==='img'){const a=(el.getAttribute('alt')||el.getAttribute('aria-label')||'').trim();const s=el.currentSrc||el.getAttribute('src')||'';const nm=s?decodeURIComponent(s.split('?')[0].split('/').pop()||''):'';const raw=a||nm||'Image';return raw.length>26?raw.slice(0,25)+'…':raw;}if(tg==='svg')return(el.getAttribute('aria-label')||el.querySelector('title')?.textContent||'Chart').trim().slice(0,26);if(tg==='table')return'Table';if(tg==='pre')return'Code block';const t=(el.getAttribute('aria-label')||el.innerText||el.value||el.getAttribute('placeholder')||'').replace(/\s+/g,' ').trim();if(t)return(t.length>26?t.slice(0,25)+'…':t);return el.id?'#'+el.id:tg;};const mount=()=>{if(root)return root;const host=document.createElement('div');host.id='hive-pt-host';host.style.cssText='position:fixed;inset:0;pointer-events:none;z-index:2147483647';root=host.attachShadow({mode:'closed'});root.innerHTML='<style>.b{position:fixed;pointer-events:none;border:2px solid #5b9bf8;background:rgba(91,155,248,.13);border-radius:6px;display:none}.t{position:fixed;pointer-events:none;background:#15171c;color:#f3f4f6;border:1px solid #353a47;border-radius:6px;padding:2px 7px;font:11px/1.4 ui-monospace,Menlo,monospace;max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;display:none}</style><div class="b"></div><div class="t"></div>';box=root.querySelector('.b');tag=root.querySelector('.t');(document.documentElement||document.body).append(host);return root;};const hideAll=()=>{if(box)box.style.display='none';if(tag)tag.style.display='none';};const setMode=v=>{on=!!v;if(!on)hideAll();for(const f of document.querySelectorAll('iframe')){try{f.contentWindow?.postMessage({__hivePointMode:on},'*');}catch{}}};window.__hiveSetPoint=setMode;addEventListener('message',e=>{if(e.data&&typeof e.data.__hivePointMode==='boolean')setMode(e.data.__hivePointMode);});addEventListener('pointermove',e=>{if(!on)return;const el=document.elementFromPoint(e.clientX,e.clientY);if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME')return;mount();const r=el.getBoundingClientRect();Object.assign(box.style,{display:'block',left:r.left+'px',top:r.top+'px',width:r.width+'px',height:r.height+'px'});tag.textContent=lbl(el)+'  '+sel(el);Object.assign(tag.style,{display:'block',left:Math.max(6,Math.min(innerWidth-266,r.left))+'px',top:Math.max(6,r.top-24)+'px'});},true);addEventListener('click',e=>{const el=e.target&&e.target.nodeType===1?e.target:e.target?.parentElement;if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME'||(!on&&!e.altKey))return;e.preventDefault();e.stopImmediatePropagation();const r=el.getBoundingClientRect(),s=sel(el),tg=el.tagName.toLowerCase(),src=tg==='img'?(el.currentSrc||el.getAttribute('src')||''):'',text=(el.getAttribute('alt')||el.innerText||el.getAttribute('aria-label')||el.value||'').trim().slice(0,200),label=lbl(el);const rect={x:Math.round(r.left),y:Math.round(r.top),w:Math.round(r.width),h:Math.round(r.height)};setMode(false);requestAnimationFrame(()=>requestAnimationFrame(()=>post({kind:'pick',selector:s,tag:tg,text,label,src,rect,frameHref:location.href})));},true);addEventListener('keydown',e=>{if(e.key==='Escape'&&on){e.preventDefault();setMode(false);post({kind:'mode',active:false});}},true);})();
    """#
    private static let mediaCache: NSCache<NSString, CachedSchemePayload> = { let c = NSCache<NSString, CachedSchemePayload>(); c.totalCostLimit = 64 * 1024 * 1024; return c }()
    private static let htmlCache: NSCache<NSString, NSData> = { let c = NSCache<NSString, NSData>(); c.totalCostLimit = 24 * 1024 * 1024; return c }()
    private static let mediaSession: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral; cfg.httpMaximumConnectionsPerHost = 8; cfg.timeoutIntervalForRequest = 30
        return URLSession(configuration: cfg)
    }()
    static func revealFallbackMs(for id: Int) -> Int { 300 }
    static func cacheKey(for path: String, serverBase: String) -> String { serverBase.isEmpty ? path : "\(serverBase)|\(path)" }
    static func cachedHTML(for path: String, id: Int, serverBase: String = "") -> Data? {
        htmlCache.object(forKey: cacheKey(for: path, serverBase: serverBase) as NSString) as Data?
    }
    static func storeCachedHTML(_ data: Data, for path: String, id: Int, serverBase: String = "") {
        guard !data.isEmpty else { return }
        let nsData = data as NSData
        htmlCache.setObject(nsData, forKey: cacheKey(for: path, serverBase: serverBase) as NSString, cost: data.count)
    }
    static func evictCachedHTML(for path: String, id: Int, serverBase: String = "") {
        htmlCache.removeObject(forKey: cacheKey(for: path, serverBase: serverBase) as NSString)
    }
    func makeCoordinator() -> Coordinator { Coordinator(loading: $loading, bridge: bridge) }
    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration(); config.websiteDataStore = Self.sharedMediaDataStore
        config.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { config.preferences.isElementFullscreenEnabled = true }
        config.setURLSchemeHandler(context.coordinator, forURLScheme: "hive-view")
        config.userContentController.add(context.coordinator, name: "hive")
        config.userContentController.addUserScript(WKUserScript(source: Self.mediaScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .page))
        if bridge != nil {
            config.userContentController.add(context.coordinator, contentWorld: .page, name: "hiveDiag")
            config.userContentController.addUserScript(WKUserScript(source: Self.diagScript, injectionTime: .atDocumentStart, forMainFrameOnly: false, in: .page))
        }
        if bridge != nil || onPickElement != nil {
            config.userContentController.add(context.coordinator, contentWorld: .defaultClient, name: "hivePoint")
            config.userContentController.addUserScript(WKUserScript(source: Self.pointScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .defaultClient))
        }
        if onQuote != nil {
            config.userContentController.add(context.coordinator, contentWorld: .defaultClient, name: "hiveOutcomeSelect")
            config.userContentController.addUserScript(WKUserScript(source: Self.outcomeSelectionScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false, in: .defaultClient))
        }
        let view = DropForwardingWebView(frame: .zero, configuration: config); view.navigationDelegate = context.coordinator; view.uiDelegate = context.coordinator
        context.coordinator.webView = view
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
    func updateNSView(_ view: WKWebView, context: Context) {
        (view as? DropForwardingWebView)?.onDropFile = onDropFile
        context.coordinator.webView = view; context.coordinator.onEmpty = onEmpty; context.coordinator.onFailed = onFailed; context.coordinator.bridge = bridge
        context.coordinator.onQuote = onQuote; context.coordinator.onPickElement = onPickElement; context.coordinator.onExitSelectMode = onExitSelectMode
        context.coordinator.syncSelectMode(selectMode, in: view)
        bridge?.webView = view; context.coordinator.show(id, version, customPath: customPath, in: view, inViewUpdate: true)
    }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        QuoteFloatingPanel.shared.hide(ifOwner: view)
        coordinator.cancel()
        view.stopLoading()
        view.navigationDelegate = nil; view.uiDelegate = nil
        let ucc = view.configuration.userContentController; ucc.removeAllUserScripts(); ucc.removeScriptMessageHandler(forName: "hive")
        ucc.removeScriptMessageHandler(forName: "hiveDiag", contentWorld: .page); ucc.removeScriptMessageHandler(forName: "hivePoint", contentWorld: .defaultClient)
        ucc.removeScriptMessageHandler(forName: "hiveOutcomeSelect", contentWorld: .defaultClient)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", html = Data(), task = 0, loadedTask = Int.min, loadedPath = "", loadedServer = ""
        private var pendingDoc = Data(), docSeq = 0, fetchSeq = 0, lastSelectMode = false
        private var navigation: WKNavigation?, fetchTask: Task<Void, Never>?, revealTask: Task<Void, Never>?, fetching = Set<ObjectIdentifier>()
        private var downloads: [WKDownload: URL] = [:]
        private let loading: Binding<Bool>
        private var wantLoading = false
        weak var webView: WKWebView?
        var bridge: WorkspaceBridge?
        var onQuote: ((String) -> Void)?
        var onPickElement: ((WorkspaceElementRef) -> Void)?
        var onExitSelectMode: (() -> Void)?
        var onEmpty: (() -> Void)?
        var onFailed: ((String) -> Void)?
        private var docLoading = false
        init(loading: Binding<Bool>, bridge: WorkspaceBridge?) { self.loading = loading; self.bridge = bridge }
        func syncSelectMode(_ on: Bool, in view: WKWebView) {
            guard bridge == nil, on != lastSelectMode else { return }
            lastSelectMode = on
            view.evaluateJavaScript("window.__hiveSetPoint?.(\(on ? "true" : "false"))", in: nil, in: .defaultClient) { _ in }
        }
        func cancel() {
            shown = ""; navigation = nil; docLoading = false; fetchSeq += 1
            fetchTask?.cancel(); fetchTask = nil; revealTask?.cancel(); revealTask = nil
            fetching.removeAll()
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
            docSeq += 1; docLoading = true
            let appMode = (task == -3 || loadedPath.hasPrefix("/app/"))
            let node = IdeStore.shared.node
            pendingDoc = TaskDashboard.prepareMediaDoc(raw, serverBase: node?.base ?? loadedServer, token: node?.token ?? "", appMode: appMode)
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
                        if id > 0 { self.onEmpty?() }
                        self.onFailed?(msg)
                    }
                    self.reveal(view); return
                }
                TaskDashboard.storeCachedHTML(data, for: path, id: id, serverBase: serverBase)
                guard data != self.html || id != self.loadedTask else { self.reveal(view); return }
                let shouldBlank = self.html.isEmpty
                self.html = data; self.loadedTask = id; self.loadedPath = path; self.loadedServer = serverBase
                if shouldBlank { view.alphaValue = 0; self.setLoading(true) }
                self.bridge?.resetErrors(); self.loadDoc(data, in: view); self.scheduleRevealFallback(id: id, in: view)
            }
        }
        func show(_ id: Int, _ version: Int64, customPath: String? = nil, in view: WKWebView, inViewUpdate: Bool = false) {
            let path = customPath ?? (id == -1 ? "/api/knowledge/view?tab=\(IdeStore.shared.kbViewTab)" : "/api/tasks/\(id)/view?composer=1")
            let serverBase = IdeStore.shared.node?.base ?? ""
            let key = "\(id).\(version).\(path)"; guard key != shown else { return }; shown = key; task = id
            let isFirst = html.isEmpty || id != loadedTask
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
            if message.name == "hiveOutcomeSelect" {
                let kind = m["kind"] as? String ?? ""
                guard let wv = webView else { return }
                if kind == "clear" { QuoteFloatingPanel.shared.hide(ifOwner: wv); return }
                let text = (m["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { QuoteFloatingPanel.shared.hide(ifOwner: wv); return }
                if kind == "quote" { QuoteFloatingPanel.shared.hide(ifOwner: wv); onQuote?(text); return }
                if kind == "selection", let rectDict = m["rect"] as? [String: Any] {
                    let rx = CGFloat((rectDict["x"] as? NSNumber)?.doubleValue ?? 0)
                    let ry = CGFloat((rectDict["y"] as? NSNumber)?.doubleValue ?? 0)
                    let rw = max(4, CGFloat((rectDict["w"] as? NSNumber)?.doubleValue ?? 0))
                    let rh = max(14, CGFloat((rectDict["h"] as? NSNumber)?.doubleValue ?? 0))
                    let viewY = wv.isFlipped ? ry : (wv.bounds.height - ry - rh)
                    let rectInView = NSRect(x: rx, y: viewY, width: rw, height: rh)
                    if ReplyTextView.active != nil { ReplyTextView.active?.clearSelection(); ReplyTextView.active = nil }
                    QuoteFloatingPanel.shared.show(for: wv, rectInView: rectInView, snippet: text) { [weak self, weak wv] in
                        self?.onQuote?(text)
                        wv?.evaluateJavaScript("try{window.getSelection()?.removeAllRanges()}catch{}", in: nil, in: .page) { _ in }
                    }
                }
                return
            }
            if message.name == "hivePoint" {
                let kind = m["kind"] as? String ?? ""
                if let bridge {
                    if kind == "mode" { bridge.togglePoint(m["active"] as? Bool ?? false) }
                    else if kind == "pick" { bridge.handlePointPick(payload: m, isMainFrame: message.frameInfo.isMainFrame) }
                    return
                }
                if kind == "mode" {
                    if (m["active"] as? Bool) == false { lastSelectMode = false; onExitSelectMode?() }
                } else if kind == "pick", let onPickElement {
                    lastSelectMode = false; onExitSelectMode?()
                    let selector = m["selector"] as? String ?? "", tag = m["tag"] as? String ?? ""
                    let text = m["text"] as? String ?? "", label = m["label"] as? String ?? ""
                    let imgSrc = m["src"] as? String ?? "", frameHref = m["frameHref"] as? String ?? ""
                    let rectDict = m["rect"] as? [String: Any] ?? [:]
                    let wv = webView
                    Task {
                        var localCropPath = ""
                        if let wv, wv.bounds.width > 16, wv.bounds.height > 16 {
                            let rx = CGFloat((rectDict["x"] as? NSNumber)?.doubleValue ?? 0)
                            let ry = CGFloat((rectDict["y"] as? NSNumber)?.doubleValue ?? 0)
                            let rw = CGFloat((rectDict["w"] as? NSNumber)?.doubleValue ?? 0)
                            let rh = CGFloat((rectDict["h"] as? NSNumber)?.doubleValue ?? 0)
                            let raw = rw > 2 && rh > 2 ? CGRect(x: rx, y: ry, width: rw, height: rh).insetBy(dx: -12, dy: -12) : wv.bounds
                            let clamped = raw.intersection(wv.bounds)
                            let cfg = WKSnapshotConfiguration(); cfg.rect = clamped.width >= 16 && clamped.height >= 16 ? clamped : wv.bounds
                            let img: NSImage? = await withCheckedContinuation { cont in wv.takeSnapshot(with: cfg) { img, _ in cont.resume(returning: img) } }
                            if let img, let tiff = img.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]),
                               let saved = try? ChatAttachments.save(png, extension: "png") { localCropPath = saved.path }
                        }
                        onPickElement(WorkspaceElementRef(label: label, selector: selector, tag: tag, text: text, frameHref: imgSrc.isEmpty ? frameHref : imgSrc, cropPath: localCropPath))
                    }
                }
                return
            }
            guard let type = m["type"] as? String else { return }
            if type == "pointToggle" { bridge?.togglePoint((m["body"] as? [String: Any])?["on"] as? Bool); return }
            let src = (m["sourceTask"] as? NSNumber)?.intValue ?? 0
            let body = m["body"] as? [String: Any] ?? [:]
            IdeStore.shared.viewMessage(src > 0 ? src : task, type, body)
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
               let answer = HTTPURLResponse(url: url, statusCode: hit.statusCode, httpVersion: "HTTP/1.1", headerFields: hit.headers) {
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
                guard let answer = HTTPURLResponse(url: url, statusCode: http.statusCode, httpVersion: "HTTP/1.1", headerFields: hdrs) else { return schemeTask.didFailWithError(URLError(.resourceUnavailable)) }
                schemeTask.didReceive(answer); schemeTask.didReceive(data); schemeTask.didFinish()
            }
        }
        func webView(_ webView: WKWebView, stop schemeTask: WKURLSchemeTask) { fetching.remove(ObjectIdentifier(schemeTask)) }
        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            if navigation === self.navigation { docLoading = false; reveal(webView) }
        }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            guard navigation === self.navigation else { return }
            docLoading = false; shown = ""
            onFailed?(error.localizedDescription)
            reveal(webView)
        }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            self.webView(webView, didFail: navigation, withError: error)
        }
        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            docLoading = false; shown = ""; html = Data()
            onFailed?("Page renderer crashed. Click Retry to reload.")
            reveal(webView)
        }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            guard navigation === self.navigation else { return }
            docLoading = false; reveal(webView)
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

struct SubagentHistoryBody: View {
    let sub: SubagentItem; var projectSlug: String? = nil; var baseDir: String? = nil
    @ObservedObject var s: IdeStore
    @Binding var opened: Set<Int>
    private enum Row: Identifiable {
        case msg(ChatEntry), instructions(Int, String), note(Int, String), steps(Int, [ChatEntry]), thinking(Int, [ChatEntry], Int64)
        var id: Int { switch self { case .msg(let e): e.id; case .instructions(let i, _): i; case .note(let i, _): i; case .steps(let i, _): i; case .thinking(let i, _, _): i } }
        var firstAt: Int64 { switch self { case .msg(let e): e.at; case .instructions, .note: 0; case .steps(_, let l): l.first?.at ?? 0; case .thinking(_, let l, _): l.first?.at ?? 0 } }
    }
    static func compactFailoverNote(_ raw: String) -> String? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), low = t.lowercased()
        guard low.contains("auto-switched provider") || low.contains("[failover]") || (low.contains("switched") && (low.contains("quota") || low.contains("upgrade to plus") || low.contains("antigravity") || low.contains("codex") || low.contains("claude"))) else { return nil }
        if let re = try? NSRegularExpression(pattern: #"(?:switched(?:\s+provider)?(?:\s+from\s+\S+)?\s+to\s+)([A-Za-z0-9._-]+(?:\s*\([^)]+\))?)"#, options: [.caseInsensitive]),
           let m = re.firstMatch(in: t, range: NSRange(location: 0, length: (t as NSString).length)), m.range(at: 1).location != NSNotFound {
            let target = (t as NSString).substring(with: m.range(at: 1)).trimmingCharacters(in: .whitespacesAndNewlines)
            if !target.isEmpty { return "Switched to \(target)" }
        }
        return "Switched provider"
    }
    static func shouldSuppressConsecutiveFailover(previousNote: String?, nextNote: String) -> Bool {
        guard let prev = previousNote?.trimmingCharacters(in: .whitespacesAndNewlines), !prev.isEmpty else { return false }
        return prev.caseInsensitiveCompare(nextNote.trimmingCharacters(in: .whitespacesAndNewlines)) == .orderedSame
    }
    static func liveActivityLine(from log: [ChatEntry], sub: SubagentItem, nowMs: Int64) -> String {
        let trim: (String) -> String = { $0.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines) }
        var label = ""
        var latestAt: Int64 = sub.updated
        for e in log.reversed() {
            if e.at > latestAt { latestAt = e.at }
            guard label.isEmpty else { continue }
            if e.who == "tool" || e.who == "progress" {
                let raw = trim(e.text)
                if !raw.isEmpty && !IdeStore.isRawJSONPayload(raw) && compactFailoverNote(raw) == nil {
                    label = raw
                } else if !e.stepInput.isEmpty {
                    let first = trim(e.stepInput.components(separatedBy: "\n").first ?? "")
                    if !first.isEmpty && !IdeStore.isRawJSONPayload(first) { label = first }
                }
            } else if e.who == "thinking" {
                let raw = trim(IdeStore.stripTrailingEndTurn(e.text))
                if !raw.isEmpty && !IdeStore.isRawJSONPayload(raw) { label = "Thinking" }
            }
        }
        if label.isEmpty {
            let fallback = trim(sub.liveLine)
            if !fallback.isEmpty && compactFailoverNote(fallback) == nil { label = fallback }
        }
        if label.count > 72 { label = String(label.prefix(71)).trimmingCharacters(in: .whitespaces) + "…" }
        var age = ""
        if latestAt > 0 && nowMs > 0 {
            let secs = max(0, Int((nowMs - latestAt) / 1000))
            if secs == 0 { age = "just now" }
            else if secs < 60 { age = "\(secs)s ago" }
            else if secs < 3600 { age = "\(secs / 60)m ago" }
            else {
                let a = IdeStore.ago(nowMs, latestAt)
                age = a.isEmpty ? "" : ((a == "now" || a.hasSuffix("ago") || a.contains(" ")) ? a : "\(a) ago")
            }
        }
        if !label.isEmpty && !age.isEmpty { return "Working — \(label) (\(age))" }
        if !label.isEmpty { return "Working — \(label)" }
        if !age.isEmpty { return "Working (\(age))" }
        return "Working…"
    }
    static func cleanTranscriptText(_ raw: String, who: String = "") -> String? {
        var s = raw.replacingOccurrences(of: "\r\n", with: "\n")
        if let st = s.range(of: "<USER_REQUEST>"), let en = s.range(of: "</USER_REQUEST>", range: st.upperBound..<s.endIndex) {
            s = String(s[st.upperBound..<en.lowerBound])
        }
        for pat in [#"<SYSTEM_MESSAGE>[\s\S]*?</SYSTEM_MESSAGE>"#, #"(?is)The following is a <SYSTEM_MESSAGE>.*?(?=\n\n|\z)"#, #"\[System Vitals[^\]]*\][\s\S]*?(?=\n\n|\z)"#] {
            if let rx = try? NSRegularExpression(pattern: pat) { s = rx.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: "") }
        }
        var kept: [String] = [], skippingRules = false
        for line in s.components(separatedBy: "\n") {
            let t = line.trimmingCharacters(in: .whitespaces), low = t.lowercased()
            if low.hasPrefix("the owner's hive rules here") || low.hasPrefix("the following system message was injected") { skippingRules = true; continue }
            if skippingRules {
                if t.isEmpty || t.hasPrefix("[") || t.hasPrefix("• R") || t.hasPrefix("- R") || t.hasPrefix("(+") { continue }
                skippingRules = false
            }
            if low.hasPrefix("• r") || low.hasPrefix("- r") || low.hasPrefix("(+") {
                if t.range(of: #"^(?:[•\-]\s*R\d+\b|\(\+\d+\s+JIT)"#, options: .regularExpression) != nil { continue }
            }
            kept.append(line)
        }
        let cleaned = kept.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty || (who == "system" && cleaned.count < 4) { return nil }
        return cleaned
    }
    static func isDelegationPrompt(_ text: String, who: String, isFirstEntry: Bool) -> Bool {
        let w = who.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard w == "owner" || w == "session input" || w == "system" else { return false }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return false }
        let low = t.lowercased()
        let hasMarker = low.hasPrefix("you own ") || low.hasPrefix("you are ") || low.contains("\n### ") || low.contains("\n## ") || low.contains("strict file ownership") || low.contains("required deliverables") || low.contains("do not run `git commit`")
        if hasMarker { return true }
        if isFirstEntry && (t.count >= 120 || t.components(separatedBy: "\n").count >= 3) { return true }
        return t.count >= 400 && t.components(separatedBy: "\n").count >= 6
    }
    private var rows: [Row] {
        var out: [Row] = []
        for (idx, e) in s.subagentLog.enumerated() {
            if e.who == "tool" {
                if case .steps(let id, let list)? = out.last { out[out.count - 1] = .steps(id, list + [e]) } else { out.append(.steps(e.id, [e])) }
            } else if e.who == "thinking" {
                let c = IdeStore.stripTrailingEndTurn(e.text).trimmingCharacters(in: .whitespacesAndNewlines); guard !c.isEmpty else { continue }
                var t = e; t.text = c
                if case .thinking(let id, let list, _)? = out.last { out[out.count - 1] = .thinking(id, list + [t], 0) } else { out.append(.thinking(t.id, [t], 0)) }
            } else if let note = Self.compactFailoverNote(e.text) {
                if case .note(_, let prev)? = out.last, Self.shouldSuppressConsecutiveFailover(previousNote: prev, nextNote: note) { continue }
                out.append(.note(e.id, note))
            } else if let cleaned = Self.cleanTranscriptText(e.text, who: e.who) {
                if e.id == 0 || Self.isDelegationPrompt(cleaned, who: e.who, isFirstEntry: idx == 0) {
                    out.append(.instructions(e.id, cleaned))
                } else {
                    var copy = e; copy.text = cleaned; out.append(.msg(copy))
                }
            }
        }
        for i in out.indices { if case .thinking(let id, let l, _) = out[i] { out[i] = .thinking(id, l, TraceCraftHelpers.thoughtDurationMs(for: l, nextAt: i + 1 < out.count ? out[i + 1].firstAt : nil)) } }
        return out
    }
    @State private var expandedInstructions: Set<Int> = []
    @ViewBuilder private func instructionsDisclosure(id: Int, text: String) -> some View {
        let isOpen = expandedInstructions.contains(id)
        VStack(alignment: .leading, spacing: 6) {
            Button { if isOpen { expandedInstructions.remove(id) } else { expandedInstructions.insert(id) } } label: {
                HStack(spacing: 5) {
                    Text("Instructions").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint)
                        .rotationEffect(.degrees(isOpen ? 180 : 0))
                    Spacer(minLength: 0)
                }.frame(minHeight: 24).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if isOpen {
                RichOutcomeView(markdown: text, baseDir: baseDir, projectSlug: projectSlug, onQuote: { _ in }, onOpenLink: { s.openHiveTarget($0, projectSlug: projectSlug, baseDir: baseDir) })
                    .padding(10).frame(maxWidth: .infinity, alignment: .leading)
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
            }
        }
    }
    @ViewBuilder private var liveWorkingFooter: some View {
        TimelineView(.periodic(from: .now, by: 1)) { ctx in
            let line = Self.liveActivityLine(from: s.subagentLog, sub: sub, nowMs: Int64(ctx.date.timeIntervalSince1970 * 1000))
            HStack(spacing: 6) {
                Spinner(accent: true)
                Text(line).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.tail)
            }.help(line)
        }
    }
    @State private var visibleCount = 60
    var body: some View {
        VStack(spacing: 0) {
            if sub.isPausedOrError && !sub.needsSummary.isEmpty {
                let statusColor: Color = sub.isError ? Ink.alert : (sub.isOwnerWaiting ? Ink.honey : Ink.muted)
                let whyTrim = sub.why.trimmingCharacters(in: .whitespacesAndNewlines), needTrim = sub.need.trimmingCharacters(in: .whitespacesAndNewlines)
                VStack(alignment: .leading, spacing: 4) {
                    Text(sub.needsStatusLabel).font(Ink.metaFont(.medium)).foregroundStyle(statusColor)
                    if !whyTrim.isEmpty { Text(Self.compactFailoverNote(whyTrim) ?? whyTrim).font(Ink.metaFont).foregroundStyle(Ink.text).textSelection(.enabled) }
                    if !needTrim.isEmpty && needTrim != whyTrim { Text(Self.compactFailoverNote(needTrim) ?? needTrim).font(Ink.metaFont).foregroundStyle(Ink.muted).textSelection(.enabled) }
                }.padding(.horizontal, 14).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card); Hair()
            }
            if s.loadingSubagent {
                VStack(spacing: 8) { Spinner(); Text("Loading subagent history…").font(Ink.bodyFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if rows.isEmpty {
                let cleanPrompt = Self.cleanTranscriptText(sub.prompt, who: "owner") ?? ""
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if cleanPrompt.isEmpty {
                            Text("No recorded messages for this subagent yet.").font(Ink.bodyFont).foregroundStyle(Ink.muted)
                        } else if Self.isDelegationPrompt(cleanPrompt, who: "owner", isFirstEntry: true) {
                            instructionsDisclosure(id: -1, text: cleanPrompt)
                        } else {
                            Text(cleanPrompt).font(Ink.bodyFont).foregroundStyle(Ink.muted).textSelection(.enabled)
                        }
                        if !sub.summary.isEmpty { Text(Self.compactFailoverNote(sub.summary) ?? sub.summary).font(Ink.metaFont).foregroundStyle(Ink.text).textSelection(.enabled) }
                        if sub.isWorking { liveWorkingFooter }
                    }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
                }.scrollIndicators(.never).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                let list = rows, shown = list.count > visibleCount ? Array(list.suffix(visibleCount)) : list
                let tailStepsId: Int? = { if case .steps(let id, _)? = shown.last { return id }; return nil }()
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            if shown.count < list.count { Button("Show earlier steps (\(list.count - shown.count) more)") { visibleCount += 60 }.buttonStyle(Pill()) }
                            ForEach(shown) { row in
                                switch row {
                                case .msg(let rawEntry):
                                    let e: ChatEntry = { if rawEntry.who == "needs you", rawEntry.needsKind.isEmpty, !sub.needsKind.isEmpty { var copy = rawEntry; copy.needsKind = sub.needsKind; return copy }; return rawEntry }()
                                    MessageView(e: e, source: sub.name, projectSlug: projectSlug, baseDir: baseDir, openTask: { s.inspectedSubagent = nil; s.open(task: $0) }, quoteText: { _ in }).equatable()
                                case .instructions(let id, let text):
                                    instructionsDisclosure(id: id, text: text)
                                case .note(_, let note):
                                    Text(note).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1)
                                case .steps(let id, let list): StepsView(steps: list, projectSlug: projectSlug, baseDir: baseDir, open: Binding(get: { opened.contains(id) }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                                case .thinking(let id, let list, let dur): ThinkingGroupView(entries: list, durationMs: dur, live: sub.isWorking && row.id == shown.last?.id, open: Binding(get: { opened.contains(id) }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                                }
                            }
                            if sub.isWorking { liveWorkingFooter }
                            Color.clear.frame(height: 1).id("sub-bottom")
                        }.padding(14).frame(maxWidth: .infinity, alignment: .leading)
                    }.scrollIndicators(.never).frame(maxWidth: .infinity, maxHeight: .infinity)
                    .onAppear { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                    .onChange(of: sub.id) { visibleCount = 60; opened.removeAll(); expandedInstructions.removeAll(); if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                    .onChange(of: s.subagentLog.last?.id) { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                    .onChange(of: s.subagentLog.count) { if let id = tailStepsId { opened.insert(id) }; DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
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

