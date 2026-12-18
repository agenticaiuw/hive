import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
import WebKit
// MARK: - Workspace & Composer
struct Workspace: View {
    @ObservedObject var s: IdeStore
    @State private var files: [URL] = []
    @State private var pendingQuote: (id: Int, text: String)?
    @State private var focusComposerToken = 0
    @State private var subRailOpen = true
    private func addQuote(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        focusComposerToken += 1; pendingQuote = (id: focusComposerToken, text: trimmed)
    }
    private func acceptDrop(_ providers: [NSItemProvider]) -> Bool {
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                _ = provider.loadObject(ofClass: URL.self) { url, _ in
                    do { guard let url else { throw CocoaError(.fileReadUnknown) }; let saved = try ChatAttachments.copy(url); DispatchQueue.main.async { files.append(saved) } }
                    catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped file" } }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    do { guard let data else { throw CocoaError(.fileReadUnknown) }; let url = try ChatAttachments.save(data, extension: type.preferredFilenameExtension ?? "png"); DispatchQueue.main.async { files.append(url) } }
                    catch { DispatchQueue.main.async { s.statusNote = "Couldn't read dropped picture" } }
                }
            }
        }; return true
    }

    var body: some View {
        let hasSubs = s.selectedChat != nil && !s.subagents.isEmpty && !s.onHome && !(s.inFolder && s.auditPlan != nil)
        GeometryReader { geo in
            let sideRail = hasSubs && geo.size.width >= 960
            HStack(spacing: 0) {
                VStack(spacing: 0) {
                    if hasSubs && !sideRail { SubagentsBar(s: s).frame(maxWidth: 760).padding(.horizontal, 28).padding(.top, 8).padding(.bottom, 4).frame(maxWidth: .infinity) }
                    if s.inFolder, let plan = s.auditPlan { CodebaseAuditView(plan: plan, s: s) }
                    else if s.sessionTab == .tasks && !s.inFolder {
                        if let t = s.task { SessionTasksView(t: t, s: s) }
                        else if s.selectedChat != nil { ChatHistoryDropHost(s: s, onQuote: addQuote, attach: { files.append($0) }, failed: { s.statusNote = "Couldn't read dropped picture" }) }
                        else { AgentsPage(s: s) }
                    } else if s.dashboard && !s.inFolder {
                        if let t = s.task { ObjectiveDashboardView(t: t, s: s).id(t.id) }
                        else if s.selectedChat != nil { VStack(spacing: 8) { Spinner(); Text("Starting agent…").font(inter(13)).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity) }
                        else { AgentsPage(s: s) }
                    } else { ChatHistoryDropHost(s: s, onQuote: addQuote, attach: { files.append($0) }, failed: { s.statusNote = "Couldn't read dropped picture" }) }
                    if !s.onHome { Composer(s: s, files: $files, pendingQuote: $pendingQuote, focusToken: focusComposerToken) }
                    if s.inFolder && s.showTerm { TerminalPane(s: s) }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .topTrailing) {
                    if sideRail && !subRailOpen {
                        Button { subRailOpen = true } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "sidebar.right").font(.system(size: 11.5, weight: .medium)); Text("Subagents").font(inter(12, .medium))
                                Text("\(s.subagents.count)").font(inter(11, .semibold)).foregroundStyle(Ink.onHoney).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.honey, in: Capsule())
                            }.foregroundStyle(Ink.text).padding(.horizontal, 10).frame(height: 28).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong))
                        }.buttonStyle(HandPlain()).handCursor().padding(.top, 12).padding(.trailing, 18).help("Show subagents")
                    }
                }
                if sideRail && subRailOpen {
                    Rectangle().fill(Ink.line).frame(width: 1)
                    SubagentsRail(s: s, open: $subRailOpen).frame(width: s.inspectedSubagent != nil ? min(430, geo.size.width * 0.42) : 320)
                }
            }
            .onDrop(of: [UTType.fileURL, .image], isTargeted: nil, perform: acceptDrop)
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
    func handlePointSubmit(taskId: Int, payload: [String: Any], isMainFrame: Bool) {
        guard taskId > 0, let prompt = (payload["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !prompt.isEmpty else { return }
        togglePoint(false)
        let selector = payload["selector"] as? String ?? "", tag = payload["tag"] as? String ?? "", text = payload["text"] as? String ?? ""
        let frameHref = payload["frameHref"] as? String ?? "", rectDict = payload["rect"] as? [String: Any] ?? [:]
        let recentErrs = Array(diagErrors.suffix(6))
        Task {
            var cropPath = ""
            if let wv = webView, wv.bounds.width > 16, wv.bounds.height > 16 {
                var ox: CGFloat = 0, oy: CGFloat = 0
                if !isMainFrame, let enc = try? JSONSerialization.data(withJSONObject: [frameHref]), let arg = String(data: enc, encoding: .utf8) {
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
                if let img, let tiff = img.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                    _ = try? ChatAttachments.save(png, extension: "png")
                    if let up = await IdeStore.shared.api("POST", "/api/files?node=mac&name=point-edit.png", body: ["data": png.base64EncodedString()], timeout: 60) as? [String: Any],
                       let p = up["path"] as? String { cropPath = p }
                }
            }
            var fullPrompt = prompt
            if !cropPath.isEmpty { fullPrompt += "\nAttachment: \(cropPath)" }
            if !recentErrs.isEmpty {
                let errLines = recentErrs.map { "[\($0["kind"] as? String ?? "error")] \($0["msg"] as? String ?? "")" }.joined(separator: "\n")
                fullPrompt += "\nRecent Workspace runtime errors:\n\(errLines)"
            }
            var body: [String: Any] = ["kind": "point", "selector": selector, "tag": tag, "text": text, "rect": rectDict, "frameHref": frameHref, "prompt": fullPrompt]
            if !cropPath.isEmpty { body["screenshot"] = cropPath }
            if !recentErrs.isEmpty { body["errors"] = recentErrs }
            _ = await IdeStore.shared.api("POST", "/api/tasks/\(taskId)/action", body: body, timeout: 30)
            IdeStore.shared.flash("Sent edit to agent")
        }
    }
}

struct TaskDashboard: NSViewRepresentable {
    let id: Int; let version: Int64; @Binding var loading: Bool; var bridge: WorkspaceBridge? = nil
    static let base = URL(string: "hive-view://task/")!
    static let lock = "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' http://127.0.0.1:* http://localhost:*; script-src 'unsafe-inline' blob:; worker-src blob:; frame-src hive-view: http://127.0.0.1:* http://localhost:* blob:; img-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; media-src data: blob: hive-view: http://127.0.0.1:* http://localhost:*; font-src data: hive-view: http://127.0.0.1:* http://localhost:*; connect-src hive-view: http://127.0.0.1:* http://localhost:* ws://127.0.0.1:* ws://localhost:* blob: data:; form-action 'none'\">"
    // .page world (.atDocumentStart, all frames): 50-event ring buffer capturing console.error, window.onerror, unhandledrejection, failed fetch (>=400/throw), and WebSocket errors on local/hive-view origins.
    static let diagScript = #"""
    (()=>{const h=location.hostname,ok=location.protocol==='hive-view:'||h==='127.0.0.1'||h==='localhost'||h==='[::1]';if(!ok||window.__hiveDiagOn)return;window.__hiveDiagOn=1;const buf=window.__hiveDiag=[];const fmt=a=>{if(a instanceof Error)return a.stack||a.message;if(a&&typeof a==='object'){try{return JSON.stringify(a);}catch{}}return String(a);};const push=(kind,msg)=>{const m=String(msg||'').replace(/\s+/g,' ').trim().slice(0,280);if(!m)return;const ev={kind,msg:m,href:location.href,at:Date.now()};buf.push(ev);if(buf.length>50)buf.shift();try{window.webkit?.messageHandlers?.hiveDiag?.postMessage({count:buf.length,event:ev});}catch{}};const ce=console.error;if(typeof ce==='function')console.error=function(...a){try{push('console.error',a.map(fmt).join(' '));}catch{}return ce.apply(this,a);};addEventListener('error',e=>{const m=e.message||(e.target&&(e.target.src||e.target.href)?'Failed to load '+(e.target.src||e.target.href):'');if(m)push('error',m+(e.filename?' ('+e.filename.split('/').pop()+':'+e.lineno+')':''));},true);addEventListener('unhandledrejection',e=>push('unhandledrejection',fmt(e.reason)));const of=window.fetch;if(typeof of==='function')window.fetch=function(inp,init){const u=typeof inp==='string'?inp:(inp&&inp.url)||'',m=(init&&init.method)||(inp&&inp.method)||'GET';return of.apply(this,arguments).then(r=>{if(r&&r.status>=400)push('fetch',m+' '+u+' -> '+r.status);return r;},err=>{push('fetch',m+' '+u+' -> '+fmt(err));throw err;});};const OW=window.WebSocket;if(typeof OW==='function'){class HWS extends OW{constructor(u,p){super(...arguments);this.addEventListener('error',()=>push('websocket','WebSocket error: '+u));}}window.WebSocket=HWS;}})();
    """#
    // .defaultClient world (.atDocumentEnd, all frames): isolated Shadow DOM ⌖ Point-to-Edit element highlighter + dark popover across both single-file HTML and cross-origin localhost iframes.
    static let pointScript = #"""
    (()=>{if(window.__hivePtOn)return;window.__hivePtOn=1;let on=false,root=null,box=null,tag=null,pop=null;const post=m=>{try{window.webkit?.messageHandlers?.hivePoint?.postMessage(m);}catch{}};window.__hiveFrameOffset=href=>{const fs=[...document.querySelectorAll('iframe')];const f=fs.find(x=>href&&x.src&&(x.src===href||href.startsWith(x.src)))||document.getElementById('lp-live')||fs.find(x=>x.getBoundingClientRect().width>40);if(!f)return[0,0];const r=f.getBoundingClientRect();return[Math.round(r.left),Math.round(r.top)];};const sel=el=>{if(!el||el.nodeType!==1)return'';if(el.id&&/^[A-Za-z_][\w-]*$/.test(el.id))return'#'+el.id;const out=[];for(let c=el;c&&c.nodeType===1&&c!==document.body&&c!==document.documentElement&&out.length<4;c=c.parentElement){if(c.id&&/^[A-Za-z_][\w-]*$/.test(c.id)){out.unshift('#'+c.id);break;}let s=c.tagName.toLowerCase();const cl=typeof c.className==='string'?c.className.trim().split(/\s+/).find(x=>/^[a-z][\w-]{1,22}$/i.test(x)):'';if(cl)s+='.'+cl;const sibs=c.parentElement?[...c.parentElement.children].filter(x=>x.tagName===c.tagName):[];if(sibs.length>1)s+=':nth-of-type('+(sibs.indexOf(c)+1)+')';out.unshift(s);}return out.join(' > ')||el.tagName.toLowerCase();};const mount=()=>{if(root)return root;const host=document.createElement('div');host.id='hive-pt-host';host.style.cssText='position:fixed;inset:0;pointer-events:none;z-index:2147483647';root=host.attachShadow({mode:'closed'});root.innerHTML='<style>:host{font:12.5px/1.4 Inter,ui-sans-serif,system-ui,-apple-system,sans-serif;color:#f4efe4}.b{position:fixed;pointer-events:none;border:2px solid #ebb852;background:rgba(235,184,82,.11);border-radius:6px;display:none}.t{position:fixed;pointer-events:none;background:#191714;color:#f4efe4;border:1px solid #3f3932;border-radius:6px;padding:2px 7px;font:11px/1.4 ui-monospace,Menlo,monospace;max-width:260px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;display:none}.p{position:fixed;pointer-events:auto;width:278px;padding:11px;border-radius:12px;background:#191714;border:1px solid #3f3932;box-shadow:0 16px 40px rgba(0,0,0,.68);display:flex;flex-direction:column;gap:8px}.h{display:flex;align-items:center;gap:6px;font-size:11.5px;color:#aaa193}.h b{color:#ebb852}.h code{flex:1;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#f4efe4;font:11px ui-monospace,Menlo,monospace}textarea{width:100%;min-height:54px;resize:none;padding:7px 9px;border-radius:8px;border:1px solid #3f3932;background:#11100e;color:#f4efe4;font:inherit;outline:0;box-sizing:border-box}textarea:focus{border-color:#ebb852}.r{display:flex;justify-content:flex-end;gap:6px}button{height:26px;padding:0 10px;border-radius:7px;border:1px solid #3f3932;background:#221f1b;color:#aaa193;font:500 12px inherit;cursor:pointer}button:hover{color:#f4efe4}button.go{border-color:transparent;background:#ebb852;color:#1d1404;font-weight:650}</style><div class="b"></div><div class="t"></div>';box=root.querySelector('.b');tag=root.querySelector('.t');(document.documentElement||document.body).append(host);return root;};const hidePop=()=>{pop?.remove();pop=null;};const hideAll=()=>{hidePop();if(box)box.style.display='none';if(tag)tag.style.display='none';};const setMode=v=>{on=!!v;if(!on)hideAll();for(const f of document.querySelectorAll('iframe')){try{f.contentWindow?.postMessage({__hivePointMode:on},'*');}catch{}}};window.__hiveSetPoint=setMode;addEventListener('message',e=>{if(e.data&&typeof e.data.__hivePointMode==='boolean')setMode(e.data.__hivePointMode);});const openPop=el=>{mount();hidePop();const r=el.getBoundingClientRect(),s=sel(el);Object.assign(box.style,{display:'block',left:r.left+'px',top:r.top+'px',width:r.width+'px',height:r.height+'px'});const p=pop=document.createElement('div');p.className='p';p.style.left=Math.max(10,Math.min(innerWidth-288,r.left))+'px';p.style.top=Math.max(10,Math.min(innerHeight-156,r.bottom+8>innerHeight-150?Math.max(10,r.top-146):r.bottom+8))+'px';p.innerHTML='<div class="h"><b>⌖</b><code></code><button type="button" data-x>✕</button></div><textarea placeholder="What should the agent change?"></textarea><div class="r"><button type="button" data-x>Cancel</button><button type="button" class="go">Send</button></div>';p.querySelector('code').textContent=s;const ta=p.querySelector('textarea');const submit=()=>{const prompt=ta.value.trim();if(!prompt){ta.focus();return;}const rect={x:Math.round(r.left),y:Math.round(r.top),w:Math.round(r.width),h:Math.round(r.height)};const text=(el.innerText||el.getAttribute('aria-label')||el.value||'').trim().slice(0,200);const tg=el.tagName.toLowerCase();setMode(false);requestAnimationFrame(()=>requestAnimationFrame(()=>post({kind:'submit',selector:s,tag:tg,text,rect,frameHref:location.href,prompt})));};p.querySelectorAll('[data-x]').forEach(b=>b.onclick=()=>{hidePop();if(!on)hideAll();});p.querySelector('.go').onclick=submit;ta.onkeydown=ev=>{if(ev.key==='Escape'){ev.preventDefault();hidePop();if(!on)hideAll();}else if(ev.key==='Enter'&&!ev.shiftKey){ev.preventDefault();submit();}};root.append(p);ta.focus();};addEventListener('pointermove',e=>{if(!on||pop)return;const el=document.elementFromPoint(e.clientX,e.clientY);if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME')return;mount();const r=el.getBoundingClientRect();Object.assign(box.style,{display:'block',left:r.left+'px',top:r.top+'px',width:r.width+'px',height:r.height+'px'});tag.textContent=sel(el);Object.assign(tag.style,{display:'block',left:Math.max(6,Math.min(innerWidth-266,r.left))+'px',top:Math.max(6,r.top-24)+'px'});},true);addEventListener('click',e=>{const el=e.target&&e.target.nodeType===1?e.target:e.target?.parentElement;if(!el||el.id==='hive-pt-host'||el.tagName==='IFRAME'||(!on&&!e.altKey))return;e.preventDefault();e.stopImmediatePropagation();openPop(el);},true);addEventListener('keydown',e=>{if(e.key==='Escape'&&(pop||on)){e.preventDefault();if(pop){hidePop();if(!on)hideAll();}else{setMode(false);post({kind:'mode',active:false});}}},true);})();
    """#
    private static let mediaCache: NSCache<NSString, CachedSchemePayload> = { let c = NSCache<NSString, CachedSchemePayload>(); c.totalCostLimit = 64 * 1024 * 1024; return c }()
    private static let htmlCache: NSCache<NSString, NSData> = { let c = NSCache<NSString, NSData>(); c.totalCostLimit = 24 * 1024 * 1024; return c }()
    private static let mediaSession: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral; cfg.httpMaximumConnectionsPerHost = 8; cfg.timeoutIntervalForRequest = 30
        return URLSession(configuration: cfg)
    }()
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
        let view = WKWebView(frame: .zero, configuration: config); view.navigationDelegate = context.coordinator; view.uiDelegate = context.coordinator
        bridge?.webView = view
        view.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { view.underPageBackgroundColor = NSColor(Ink.bg) }
        view.alphaValue = 0; view.wantsLayer = true; view.layer?.cornerRadius = 16; view.layer?.masksToBounds = true
        return view
    }
    func updateNSView(_ view: WKWebView, context: Context) { context.coordinator.bridge = bridge; bridge?.webView = view; context.coordinator.show(id, version, in: view) }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) {
        let ucc = view.configuration.userContentController; ucc.removeAllUserScripts(); ucc.removeScriptMessageHandler(forName: "hive")
        ucc.removeScriptMessageHandler(forName: "hiveDiag", contentWorld: .page); ucc.removeScriptMessageHandler(forName: "hivePoint", contentWorld: .defaultClient)
    }

    @MainActor final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate, WKScriptMessageHandler, WKURLSchemeHandler {
        private var shown = "", html = Data(), task = 0, loadedTask = Int.min
        private var navigation: WKNavigation?, revealTask: Task<Void, Never>?, fetching = Set<ObjectIdentifier>()
        private var downloads: [WKDownload: URL] = [:]
        private let loading: Binding<Bool>
        var bridge: WorkspaceBridge?
        init(loading: Binding<Bool>, bridge: WorkspaceBridge?) { self.loading = loading; self.bridge = bridge }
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
            revealTask?.cancel(); revealTask = nil; loading.wrappedValue = false
            guard webView.alphaValue < 0.99 else { return }
            NSAnimationContext.runAnimationGroup { $0.duration = 0.10; webView.animator().alphaValue = 1 }
        }
        func show(_ id: Int, _ version: Int64, in view: WKWebView) {
            let key = "\(id).\(version)"; guard key != shown else { return }; shown = key; task = id
            let path = id == -2 ? "/api/tasks/\(IdeStore.shared.selectedChat ?? 0)/catchup/view?embed=1" : (id == -1 ? "/api/knowledge/view?tab=\(IdeStore.shared.kbViewTab)" : (id == 0 ? "/api/life/view?tab=\(IdeStore.shared.lifeViewTab)" : "/api/tasks/\(id)/view"))
            let cacheKey = path as NSString, isFirst = html.isEmpty || id != loadedTask
            if isFirst, let cached = TaskDashboard.htmlCache.object(forKey: cacheKey) as Data? {
                html = cached; loadedTask = id; view.alphaValue = 1; loading.wrappedValue = false
                navigation = view.loadHTMLString(TaskDashboard.lock + String(decoding: cached, as: UTF8.self), baseURL: TaskDashboard.base)
            } else if isFirst { loading.wrappedValue = true }
            Task {
                let result = await IdeStore.shared.apiData("GET", path)
                guard key == shown else { return }
                guard let data = result else { reveal(view); return }
                TaskDashboard.htmlCache.setObject(data as NSData, forKey: cacheKey, cost: data.count)
                guard data != html || id != loadedTask else { reveal(view); return }
                let shouldBlank = html.isEmpty; html = data; loadedTask = id
                if shouldBlank { view.alphaValue = 0; loading.wrappedValue = true }
                bridge?.resetErrors()
                navigation = view.loadHTMLString(TaskDashboard.lock + String(decoding: data, as: UTF8.self), baseURL: TaskDashboard.base)
                revealTask?.cancel()
                revealTask = Task { try? await Task.sleep(for: .milliseconds(300)); if !Task.isCancelled { reveal(view) } }
            }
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
                else if kind == "submit" { bridge?.handlePointSubmit(taskId: task, payload: m, isMainFrame: message.frameInfo.isMainFrame) }
                return
            }
            guard let type = m["type"] as? String else { return }
            if type == "pointToggle" { bridge?.togglePoint((m["body"] as? [String: Any])?["on"] as? Bool); return }
            let src = (m["sourceTask"] as? NSNumber)?.intValue ?? 0
            IdeStore.shared.viewMessage(src > 0 ? src : task, type, m["body"] as? [String: Any] ?? [:])
        }
        func webView(_ webView: WKWebView, start schemeTask: WKURLSchemeTask) {
            let isGet = (schemeTask.request.httpMethod ?? "GET").uppercased() == "GET"
            guard isGet, let url = schemeTask.request.url,
                  (url.path.hasPrefix("/api/files/") || url.path == "/inter.woff2" || (url.path.hasPrefix("/api/tasks/") && (url.path.hasSuffix("/view") || url.path.hasSuffix("/context")))),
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
            Task {
                let got = try? await TaskDashboard.mediaSession.data(for: request)
                guard fetching.remove(key) != nil else { return }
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
        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) { if navigation === self.navigation { reveal(webView) } }
        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { if navigation === self.navigation { reveal(webView) } }
        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { if navigation === self.navigation { reveal(webView) } }
        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { if navigation === self.navigation { reveal(webView) } }
        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for action: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let u = action.request.url, ["http", "https"].contains((u.scheme ?? "").lowercased()) { NSWorkspace.shared.open(u) }; return nil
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
            if action.navigationType == .linkActivated, ["http", "https"].contains(sc) {
                if action.targetFrame == nil || action.targetFrame?.isMainFrame == true || !localHttp { NSWorkspace.shared.open(url); return .cancel }
                return .allow
            }
            if localHttp && action.targetFrame?.isMainFrame == false { return .allow }
            return (sc == TaskDashboard.base.scheme && (url.path == "/" || (url.path.hasPrefix("/api/tasks/") && url.path.hasSuffix("/view")))) ? .allow : .cancel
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
                        let diffSpec = (sub.model != pModel || sub.effort != pEff) ? [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " · ") : ""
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

struct SubagentsRail: View {
    @ObservedObject var s: IdeStore
    @Binding var open: Bool
    @State private var openedSteps: Set<Int> = []
    var body: some View {
        let pModel = s.task?.agentModel ?? "", pEff = s.task?.agentEffort ?? "", pDev = s.task?.device ?? ""
        VStack(spacing: 0) {
            if let sub = s.inspectedSubagent {
                HStack(spacing: 8) {
                    Button { s.inspectedSubagent = nil } label: {
                        HStack(spacing: 4) { Image(systemName: "chevron.left").font(.system(size: 10.5, weight: .semibold)); Text("Subagents").font(inter(12.5, .medium)) }
                            .foregroundStyle(Ink.muted).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer(minLength: 4)
                    Button { s.refreshInspectedSubagent() } label: { Image(systemName: "arrow.clockwise").font(.system(size: 12)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Refresh subagent history")
                    Button { open = false } label: { Image(systemName: "sidebar.right").font(.system(size: 12.5)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Collapse subagents")
                }.padding(.horizontal, 14).padding(.vertical, 10)
                HStack(spacing: 6) {
                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(inter(14, .semibold)).lineLimit(1)
                    if !sub.status.isEmpty { Tag(text: sub.status, color: sub.status == "done" ? Ink.good : Ink.honey, fill: sub.status == "done" ? Ink.goodBg : Ink.honeyBg).fixedSize() }
                    Spacer(minLength: 0)
                }.padding(.horizontal, 14).padding(.bottom, 10)
                Hair()
                SubagentHistoryBody(sub: sub, s: s, opened: $openedSteps)
            } else {
                HStack(spacing: 8) {
                    Text("Subagents").font(inter(13, .semibold)).foregroundStyle(Ink.muted)
                    Text("\(s.subagents.count)").font(inter(11, .semibold)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 6.5).padding(.vertical, 1.5).background(Ink.hover, in: Capsule())
                    Spacer()
                    Button { open = false } label: { Image(systemName: "sidebar.right").font(.system(size: 12.5)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).contentShape(Rectangle()) }
                        .buttonStyle(HandPlain()).handCursor().help("Collapse subagents")
                }.padding(.horizontal, 14).padding(.vertical, 10)
                Hair()
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(s.subagents) { sub in
                            let diffSpec = (sub.model != pModel || sub.effort != pEff) ? [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " · ") : ""
                            let diffDev = (!sub.device.isEmpty && sub.device != pDev) ? sub.device : ""
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(inter(13.5, .semibold)).lineLimit(1)
                                    if !sub.status.isEmpty { Tag(text: sub.status, color: sub.status == "done" ? Ink.good : Ink.honey, fill: sub.status == "done" ? Ink.goodBg : Ink.honeyBg).fixedSize() }
                                    Spacer(minLength: 0)
                                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                }
                                Text(sub.liveLine.isEmpty ? (sub.status == "done" ? "Finished" : "Working…") : sub.liveLine)
                                    .font(inter(12)).foregroundStyle(sub.liveLine.isEmpty ? Ink.faint : Ink.muted).lineLimit(3)
                                if !diffSpec.isEmpty || !diffDev.isEmpty {
                                    HStack(spacing: 4) {
                                        if !diffSpec.isEmpty { Tag(text: diffSpec).lineLimit(1) }
                                        if !diffDev.isEmpty { Tag(text: diffDev).lineLimit(1).truncationMode(.middle) }
                                    }
                                }
                            }.padding(12).background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
                                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line))
                                .contentShape(RoundedRectangle(cornerRadius: 12))
                                .onTapGesture { s.openSubagentHistory(sub) }.handCursor()
                        }
                    }.padding(12)
                }
            }
        }.frame(maxHeight: .infinity).background(Ink.bg)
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
    var body: some View {
        if s.loadingSubagent {
            VStack(spacing: 8) { Spinner(); Text("Loading subagent history…").font(inter(13)).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if rows.isEmpty {
            VStack(spacing: 8) {
                Text(sub.prompt.isEmpty ? "No recorded messages for this subagent yet." : sub.prompt).font(inter(13)).foregroundStyle(Ink.muted).multilineTextAlignment(.center)
                if !sub.summary.isEmpty { Text(sub.summary).font(inter(12.5)).foregroundStyle(Ink.text).multilineTextAlignment(.center) }
            }.padding(20).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(rows) { row in
                            switch row {
                            case .msg(let e): MessageView(e: e, source: sub.name, openTask: { s.inspectedSubagent = nil; s.open(task: $0) }, quoteText: { _ in }).equatable()
                            case .steps(let id, let list): StepsView(steps: list, open: Binding(get: { opened.contains(id) }, set: { if $0 { opened.insert(id) } else { opened.remove(id) } }))
                            }
                        }
                        Color.clear.frame(height: 1).id("sub-bottom")
                    }.padding(14)
                }
                .onAppear { DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: sub.id) { DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: s.subagentLog.last?.id) { DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
                .onChange(of: s.subagentLog.count) { DispatchQueue.main.async { proxy.scrollTo("sub-bottom", anchor: .bottom) } }
            }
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
                let spec = [sub.model, sub.effort.isEmpty ? "" : Composer.effortLabel(sub.effort)].filter { !$0.isEmpty }.joined(separator: " · ")
                if !spec.isEmpty { Tag(text: spec) }
                Spacer()
                Button("Refresh") { s.refreshInspectedSubagent() }.buttonStyle(Pill())
                Button("Close") { s.inspectedSubagent = nil }.buttonStyle(Pill())
            }.padding(.horizontal, 18).padding(.vertical, 12)
            Hair()
            SubagentHistoryBody(sub: sub, s: s, opened: $opened)
        }.frame(minWidth: 640, minHeight: 500).background(Ink.bg)
    }
}

struct ObjectiveDashboardView: View {
    let t: TaskItem
    @State private var loading = true
    @State private var showSpinner = false
    @State private var showFullStatus = false
    @StateObject private var bridge = WorkspaceBridge()
    @ObservedObject var s: IdeStore
    private var latestActivityLine: String {
        if t.status == "done" { let o = IdeStore.summary(t.outcome); if !o.isEmpty { return o } }
        for e in s.log.reversed() where ["agent", "done", "needs you"].contains(e.who) { let txt = IdeStore.summary(e.text); if !txt.isEmpty { return txt } }
        for c in [t.lastLog, t.outcome, t.progress] { let txt = IdeStore.summary(c); if !txt.isEmpty { return txt } }
        return ""
    }
    var body: some View {
        let proof = t.proofStrip, needsChoice = t.status == "needs" && !t.effectiveNeedsIsError, latest = needsChoice ? "" : latestActivityLine
        let showLiveView = t.hasView || needsChoice, viewKey: Int64 = (t.viewRev > 0 ? t.viewRev : 1) * 2 + (needsChoice ? 1 : 0)
        let dotColor: Color = t.status == "done" ? Ink.good : (t.status == "working" || t.status == "needs" ? Ink.honey : Ink.faint)
        VStack(spacing: 0) {
            if showLiveView {
                TaskDashboard(id: t.id, version: viewKey, loading: $loading, bridge: bridge).background(Ink.bg).overlay { if showSpinner { Spinner() } }
                    .task(id: loading) { showSpinner = false; if loading { try? await Task.sleep(for: .milliseconds(150)); if !Task.isCancelled { showSpinner = true } } }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 10) {
                    Text("No visual Workspace for this session").font(inter(14, .semibold)).foregroundStyle(Ink.text)
                    Text("Tasks and deliverables live in Tasks; raw execution logs live in Activity.").font(inter(12.5)).foregroundStyle(Ink.faint)
                    Button("Open Tasks ›") { s.sessionTab = .tasks }.buttonStyle(Pill()).padding(.top, 4)
                }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
            }
            if showLiveView || !latest.isEmpty || !proof.line.isEmpty || needsChoice {
                Hair()
                HStack(spacing: 8) {
                    if !latest.isEmpty {
                        Button { showFullStatus.toggle() } label: {
                            HStack(spacing: 7) { Circle().fill(dotColor).frame(width: 6, height: 6); Text(latest).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.tail) }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor().help("Click to read full status")
                            .popover(isPresented: $showFullStatus, arrowEdge: .top) {
                                VStack(alignment: .leading, spacing: 10) {
                                    HStack { Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1); Spacer(); Button("Open Activity ›") { showFullStatus = false; s.sessionTab = .activity; if s.log.isEmpty { s.refreshChat() } }.buttonStyle(Pill()) }
                                    ScrollView { Text(latest).font(inter(12.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 240)
                                }.padding(14).frame(width: 440).background(Ink.card)
                            }
                    }
                    Button { s.sessionTab = .activity; if s.log.isEmpty { s.refreshChat() } } label: { Text("Activity ›").font(inter(11.5, .medium)).foregroundStyle(Ink.faint).fixedSize().contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Open full Activity log")
                    Spacer(minLength: 6)
                    if showLiveView {
                        if !bridge.diagErrors.isEmpty {
                            let n = bridge.diagErrors.count
                            Button { bridge.sendDiagToAgent(taskId: t.id) } label: {
                                HStack(spacing: 5) {
                                    Circle().fill(Ink.alert).frame(width: 5.5, height: 5.5)
                                    Text("\(n) error\(n == 1 ? "" : "s") · Send to Agent").font(inter(11.5, .medium).monospacedDigit())
                                }.foregroundStyle(Ink.alert).padding(.horizontal, 9).frame(height: 22).background(Ink.alertBg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.alertLine))
                            }.buttonStyle(HandPlain()).handCursor().fixedSize().help(bridge.latestErrorSummary.isEmpty ? "Send captured runtime errors to agent" : bridge.latestErrorSummary)
                        }
                        Button { bridge.togglePoint() } label: {
                            HStack(spacing: 4) { Text("⌖").font(.system(size: 13, weight: .medium)); if bridge.pointMode { Text("Pointing").font(inter(11.5, .medium)) } }
                                .foregroundStyle(bridge.pointMode ? Ink.honey : Ink.muted).padding(.horizontal, bridge.pointMode ? 8 : 7).frame(height: 22)
                                .background(bridge.pointMode ? Ink.honeyBg : Ink.card, in: Capsule())
                                .overlay(Capsule().strokeBorder(bridge.pointMode ? Ink.honey.opacity(0.55) : Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().fixedSize().help("Point to Edit (⌥Click any element)")
                        if t.hasView {
                            Button { bridge.saveAsAddon(taskId: t.id, title: t.displayTitle) } label: {
                                Text(bridge.publishingAddon ? "Saving…" : "Save as Add-on").font(inter(11.5, .medium)).foregroundStyle(Ink.muted)
                                    .padding(.horizontal, 8).frame(height: 22).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                            }.buttonStyle(HandPlain()).handCursor().disabled(bridge.publishingAddon).fixedSize().help("Strip personal data and save this Workspace as a reusable Add-on")
                        }
                    }
                    if !proof.line.isEmpty {
                        Text(proof.line).font(inter(11.5).monospacedDigit()).foregroundStyle(t.checksFailed > 0 || t.toolErrors > 0 ? Ink.alert : Ink.faint)
                            .lineLimit(1).truncationMode(.tail).fixedSize(horizontal: latest.isEmpty ? false : true, vertical: false).help(proof.help)
                    }
                }.padding(.horizontal, 16).frame(height: 32).background(Ink.bg)
            }
        }
    }
}

struct SessionTasksView: View {
    let t: TaskItem
    @ObservedObject var s: IdeStore
    var body: some View {
        let all = s.sessions.first { $0.id == t.groupKey }?.tasks ?? [t]
        let open = all.filter { $0.status != "done" && $0.status != "dropped" }
        let done = all.filter { $0.status == "done" }
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 8) {
                    Text("\(open.count) open · \(done.count) done").font(inter(12.5, .medium).monospacedDigit()).foregroundStyle(Ink.muted)
                    Spacer()
                }.padding(.bottom, 12)
                if !open.isEmpty {
                    SectionLabel(text: "In progress", count: open.count)
                    ForEach(Array(open.enumerated()), id: \.element.id) { i, item in
                        if i > 0 { Hair() }
                        taskRow(item)
                    }
                }
                if !done.isEmpty {
                    SectionLabel(text: "Completed", count: done.count).padding(.top, open.isEmpty ? 0 : 18)
                    ForEach(Array(done.enumerated()), id: \.element.id) { i, item in
                        if i > 0 { Hair() }
                        taskRow(item)
                    }
                }
            }.frame(maxWidth: 780).padding(.horizontal, 28).padding(.vertical, 20).frame(maxWidth: .infinity)
        }.background(Ink.bg)
    }
    private func taskRow(_ item: TaskItem) -> some View {
        let isDone = item.status == "done"
        let detail = IdeStore.summary(isDone ? item.outcome : (item.progress.isEmpty ? item.need : item.progress))
        return HStack(alignment: .top, spacing: 10) {
            Button { s.settleTask(item.id) } label: {
                Image(systemName: isDone ? "checkmark.circle.fill" : "circle").font(.system(size: 15))
                    .foregroundStyle(isDone ? Ink.good : Ink.faint).padding(.top, 2)
            }.disabled(isDone).buttonStyle(HandPlain()).handCursor()
            Button { s.open(task: item.id); s.sessionTab = .tasks } label: {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 8) {
                        Text(item.title).font(inter(13.5, .medium)).foregroundStyle(isDone ? Ink.muted : Ink.text).lineLimit(2).multilineTextAlignment(.leading)
                        Spacer(minLength: 6)
                        TaskStatus(t: item)
                        if item.updated > 0 { Text(IdeStore.ago(s.now, item.updated)).font(inter(11.5).monospacedDigit()).foregroundStyle(Ink.faint) }
                    }
                    if !detail.isEmpty {
                        Text(detail).font(inter(12.5)).foregroundStyle(Ink.faint).lineLimit(2).multilineTextAlignment(.leading)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
        }.padding(.vertical, 10).padding(.horizontal, 8)
            .background(item.id == t.id ? Ink.card.opacity(0.65) : Color.clear, in: RoundedRectangle(cornerRadius: 8))
    }
}
final class QuoteAttachmentCell: NSTextAttachmentCell {
    let preview: String
    private static let tagFont = NSFont.systemFont(ofSize: 12, weight: .semibold), bodyFont = NSFont.systemFont(ofSize: 12, weight: .regular)
    private static let tagColor = NSColor(srgbRed: 0.94, green: 0.71, blue: 0.23, alpha: 1), bodyColor = NSColor(srgbRed: 0.86, green: 0.83, blue: 0.77, alpha: 0.92)
    private static let fillColor = NSColor(srgbRed: 0.94, green: 0.71, blue: 0.23, alpha: 0.16), strokeColor = NSColor(srgbRed: 0.94, green: 0.71, blue: 0.23, alpha: 0.42)
    init(quotedText: String) {
        let oneLine = quotedText.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
        self.preview = oneLine.count > 26 ? String(oneLine.prefix(25)) + "…" : oneLine; super.init(textCell: "")
    }
    required init(coder: NSCoder) { self.preview = ""; super.init(coder: coder) }
    private var label: NSAttributedString {
        let s = NSMutableAttributedString(string: "@Quote", attributes: [.font: Self.tagFont, .foregroundColor: Self.tagColor])
        if !preview.isEmpty { s.append(NSAttributedString(string: " · \(preview)", attributes: [.font: Self.bodyFont, .foregroundColor: Self.bodyColor])) }
        return s
    }
    override func cellSize() -> NSSize { NSSize(width: min(240, ceil(label.size().width) + 16), height: 20) }
    override func cellBaselineOffset() -> NSPoint { NSPoint(x: 0, y: -4.5) }
    override func draw(withFrame cellFrame: NSRect, in controlView: NSView?) {
        let box = cellFrame.insetBy(dx: 1, dy: 0.5), path = NSBezierPath(roundedRect: box, xRadius: 6, yRadius: 6)
        Self.fillColor.setFill(); path.fill(); Self.strokeColor.setStroke(); path.lineWidth = 1; path.stroke()
        label.draw(with: box.insetBy(dx: 7, dy: 2.5), options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
    }
}
final class QuoteAttachment: NSTextAttachment {
    let quotedText: String
    init(quotedText: String) { self.quotedText = quotedText; super.init(data: nil, ofType: nil); attachmentCell = QuoteAttachmentCell(quotedText: quotedText) }
    required init?(coder: NSCoder) { self.quotedText = ""; super.init(coder: coder) }
}

final class ChatTextView: NSTextView {
    static let quoteStart: Character = "\u{E000}", quoteEnd: Character = "\u{E001}"
    var submit: (String) -> Bool = { _ in false }, attach: (URL) -> Void = { _ in }, attachmentError: () -> Void = {}
    var baseFontSize: CGFloat = 15
    var baseAttributes: [NSAttributedString.Key: Any] { [.font: NSFont.systemFont(ofSize: baseFontSize), .foregroundColor: NSColor.labelColor] }
    var encodedText: String {
        guard let ts = textStorage else { return string }
        var out = ""
        ts.enumerateAttributes(in: NSRange(location: 0, length: ts.length), options: []) { attrs, range, _ in
            if let att = attrs[.attachment] as? QuoteAttachment { out += "\(Self.quoteStart)\(att.quotedText)\(Self.quoteEnd)" }
            else { out += (ts.string as NSString).substring(with: range).replacingOccurrences(of: "\u{FFFC}", with: "") }
        }
        return out
    }
    func setEncodedText(_ encoded: String) {
        let attr = NSMutableAttributedString(); var i = encoded.startIndex
        while i < encoded.endIndex {
            if encoded[i] == Self.quoteStart, let end = encoded[encoded.index(after: i)...].firstIndex(of: Self.quoteEnd) {
                let q = String(encoded[encoded.index(after: i)..<end])
                if !q.isEmpty { attr.append(Self.quoteAttributed(q, base: baseAttributes)) }
                i = encoded.index(after: end)
            } else {
                let next = encoded[i...].firstIndex(of: Self.quoteStart) ?? encoded.endIndex
                attr.append(NSAttributedString(string: String(encoded[i..<next]), attributes: baseAttributes)); i = next
            }
        }
        textStorage?.setAttributedString(attr); typingAttributes = baseAttributes
    }
    private static func quoteAttributed(_ text: String, base: [NSAttributedString.Key: Any]) -> NSAttributedString {
        let s = NSMutableAttributedString(attachment: QuoteAttachment(quotedText: text))
        s.addAttributes([.toolTip: text, .font: base[.font] ?? NSFont.systemFont(ofSize: 15)], range: NSRange(location: 0, length: s.length))
        return s
    }
    func insertQuote(_ raw: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let ts = textStorage else { return }
        let sel = selectedRange(), loc = min(max(0, sel.location), ts.length), insert = NSMutableAttributedString()
        if loc > 0, (ts.string as NSString).substring(with: NSRange(location: loc - 1, length: 1)).rangeOfCharacter(from: .whitespacesAndNewlines) == nil {
            insert.append(NSAttributedString(string: " ", attributes: baseAttributes))
        }
        insert.append(Self.quoteAttributed(trimmed, base: baseAttributes)); insert.append(NSAttributedString(string: " ", attributes: baseAttributes))
        let replaceRange = NSRange(location: loc, length: min(sel.length, ts.length - loc))
        if shouldChangeText(in: replaceRange, replacementString: nil) {
            ts.replaceCharacters(in: replaceRange, with: insert); didChangeText(); typingAttributes = baseAttributes
            setSelectedRange(NSRange(location: loc + insert.length, length: 0))
        }
    }
    private static let imagePasteTypes: [NSPasteboard.PasteboardType] = [.png, .tiff, NSPasteboard.PasteboardType("public.jpeg"), NSPasteboard.PasteboardType("public.heic")]
    static func shouldAttachImage(from board: NSPasteboard, forPaste: Bool) -> Bool {
        guard board.availableType(from: imagePasteTypes) != nil || board.canReadObject(forClasses: [NSImage.self], options: nil) else { return false }
        guard forPaste else { return true }
        let text = (board.string(forType: .string) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return true }
        if board.availableType(from: [.rtf, .rtfd, .tabularText]) != nil { return false }
        return text.hasPrefix("http://") || text.hasPrefix("https://")
    }
    func accepts(_ pasteboard: NSPasteboard) -> Bool {
        pasteboard.availableType(from: Self.imagePasteTypes) != nil || pasteboard.canReadObject(forClasses: [NSFilePromiseReceiver.self, NSImage.self], options: nil) || pasteboard.canReadObject(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true])
    }
    @discardableResult func attachFromPasteboard(_ board: NSPasteboard, forPaste: Bool) -> Bool {
        do {
            if ChatAttachments.receivePromises(board, attach: { [weak self] in self?.attach($0) }, failed: { [weak self] in self?.attachmentError() }) { return true }
            if let urls = (board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL])?.filter({ !$0.hasDirectoryPath }), !urls.isEmpty {
                for url in urls { attach(try ChatAttachments.copy(url)) }; return true
            }
            guard Self.shouldAttachImage(from: board, forPaste: forPaste) else { return false }
            if let png = board.data(forType: .png), !png.isEmpty { attach(try ChatAttachments.save(png, extension: "png")); return true }
            if let jpg = board.data(forType: NSPasteboard.PasteboardType("public.jpeg")), !jpg.isEmpty { attach(try ChatAttachments.save(jpg, extension: "jpg")); return true }
            if let image = NSImage(pasteboard: board), let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) {
                attach(try ChatAttachments.save(png, extension: "png")); return true
            }
        } catch { attachmentError(); return true }
        return false
    }
    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool { item.action == #selector(paste(_:)) && accepts(.general) ? true : super.validateUserInterfaceItem(item) }
    override func paste(_ sender: Any?) { if !attachFromPasteboard(.general, forPaste: true) { pasteAsPlainText(sender) } }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { accepts(sender.draggingPasteboard) ? .copy : super.draggingEntered(sender) }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { accepts(sender.draggingPasteboard) ? .copy : super.draggingUpdated(sender) }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool { accepts(sender.draggingPasteboard) || super.prepareForDragOperation(sender) }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool { attachFromPasteboard(sender.draggingPasteboard, forPaste: false) || super.performDragOperation(sender) }
    override func becomeFirstResponder() -> Bool { ReplyTextView.active?.clearSelection(); return super.becomeFirstResponder() }
    @discardableResult func triggerSubmit() -> Bool {
        let live = encodedText; guard submit(live) else { return false }
        inputContext?.discardMarkedText(); textStorage?.setAttributedString(NSAttributedString()); typingAttributes = baseAttributes
        setSelectedRange(NSRange(location: 0, length: 0)); return true
    }
    override func keyDown(with event: NSEvent) {
        if (event.keyCode == 36 || event.keyCode == 76) && !hasMarkedText() {
            if event.modifierFlags.contains(.shift) { insertNewline(nil) } else { _ = triggerSubmit() }; return
        }
        super.keyDown(with: event)
    }
}
struct ChatEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var pendingQuote: (id: Int, text: String)?
    var focusToken = 0, fontSize: CGFloat = 15
    let submit: (String) -> Bool, attach: (URL) -> Void, attachmentError: () -> Void
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView(); let view = ChatTextView()
        view.baseFontSize = fontSize; view.isRichText = true; view.importsGraphics = false; view.allowsImageEditing = false; view.usesFontPanel = false
        view.drawsBackground = false; view.font = .systemFont(ofSize: fontSize); view.textColor = .labelColor; view.typingAttributes = view.baseAttributes
        view.registerForDraggedTypes([.fileURL, .png, .tiff] + NSFilePromiseReceiver.readableDraggedTypes.map { NSPasteboard.PasteboardType($0) })
        view.isVerticallyResizable = true; view.isHorizontallyResizable = false; view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true; view.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        view.setAccessibilityLabel("Message"); view.delegate = context.coordinator; view.submit = submit; view.attach = attach; view.attachmentError = attachmentError
        scroll.drawsBackground = false; scroll.hasVerticalScroller = true; scroll.documentView = view
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self; guard let view = scroll.documentView as? ChatTextView else { return }
        view.baseFontSize = fontSize
        if view.encodedText != text { view.inputContext?.discardMarkedText(); view.setEncodedText(text); view.setSelectedRange(NSRange(location: view.textStorage?.length ?? 0, length: 0)) }
        if let pq = pendingQuote, context.coordinator.lastQuoteId != pq.id { context.coordinator.lastQuoteId = pq.id; view.insertQuote(pq.text); DispatchQueue.main.async { pendingQuote = nil } }
        if context.coordinator.lastFocusToken != focusToken { context.coordinator.lastFocusToken = focusToken; DispatchQueue.main.async { view.window?.makeFirstResponder(view) } }
        view.submit = submit; view.attach = attach; view.attachmentError = attachmentError
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ChatEditor; var lastFocusToken = 0, lastQuoteId = 0
        init(_ parent: ChatEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) { if let view = notification.object as? ChatTextView { parent.text = view.encodedText } }
        func textView(_ textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            if commandSelector == #selector(NSResponder.insertNewline(_:)), let cv = textView as? ChatTextView, !cv.hasMarkedText(), !(NSApp.currentEvent?.modifierFlags.contains(.shift) ?? false) {
                parent.text = cv.encodedText; _ = cv.triggerSubmit(); return true
            }
            return false
        }
    }
}

struct Composer: View {
    @ObservedObject var s: IdeStore
    @Binding var files: [URL]
    @Binding var pendingQuote: (id: Int, text: String)?
    var focusToken = 0
    @FocusState private var focus: Bool

    private var home: Bool { s.selectedChat == nil && s.runTarget == "all" && !s.direct }
    private var blank: Bool { s.input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private var prompt: String { s.selectedChat != nil ? "Steer or reply…" : (s.inFolder ? "Ask or delegate in \(s.folderTitle)…" : "Ask or delegate anything…") }
    private var choices: [ProviderInfo] { if s.inFolder { return s.providers }; let ready = s.providers.filter(\.signedIn); return ready.isEmpty ? s.providers : ready }
    private var editingTask: Bool { (s.selectedChat ?? 0) > 0 && s.task != nil }
    private var shownProviderId: String {
        if let t = s.task { let p = t.provider.isEmpty ? t.agentKind : t.provider; if p == "agy" { return "antigravity" }; if p == "claude-agent" { return "claude" }; if !p.isEmpty { return p } }
        return s.provider
    }
    private var shownProviderInfo: ProviderInfo? { s.providers.first { $0.id == shownProviderId } }
    private var shownDefaultModel: String { shownProviderInfo?.defaultModel ?? s.defaultModel }
    private var shownDefaultEffort: String { shownProviderInfo?.defaultEffort ?? s.defaultEffort }
    private var shownModel: String { (s.task.flatMap { $0.agentModel.isEmpty ? nil : $0.agentModel }) ?? s.activeModel }
    private var shownEffort: String { if let t = s.task, !t.agentEffort.isEmpty && t.agentEffort != "default" { return t.agentEffort }; return editingTask ? shownDefaultEffort : s.activeEffort }
    private var shownModelChoices: [String] {
        var list = s.models[shownProviderId] ?? []
        if !shownDefaultModel.isEmpty && !list.contains(shownDefaultModel) { list.insert(shownDefaultModel, at: 0) }
        if !shownModel.isEmpty && !list.contains(shownModel) { list.append(shownModel) }
        return list
    }
    private var modelSummary: String { [shownProviderInfo?.label ?? (shownProviderId.isEmpty ? nil : shownProviderId.capitalized), shownModel.isEmpty ? nil : shownModel, s.mode == "plan" ? "Plan" : nil].compactMap { $0 }.joined(separator: " · ") }
    static func effortLabel(_ id: String) -> String { id == "" || id == "default" ? "Effort" : (id == "xhigh" ? "Extra high" : id.prefix(1).uppercased() + id.dropFirst()) }
    static func modelOptionLabel(_ model: String, defaultModel: String) -> String { model == defaultModel && !defaultModel.isEmpty ? "\(model) (default)" : model }
    static func effortOptionLabel(_ id: String, defaultEffort: String) -> String { let l = effortLabel(id); return id == defaultEffort && !defaultEffort.isEmpty ? "\(l) (default)" : l }
    private var effortSummary: String { Self.effortLabel(shownEffort) }
    static func mergeRestoredDraft(_ failed: String, current: String) -> String { failed.isEmpty ? current : (current.isEmpty ? failed : "\(failed)\n\(current)") }
    static func formatInlineMessage(_ encoded: String) -> String {
        var sections: [String] = [], i = encoded.startIndex
        while i < encoded.endIndex {
            if encoded[i] == ChatTextView.quoteStart, let end = encoded[encoded.index(after: i)...].firstIndex(of: ChatTextView.quoteEnd) {
                let q = String(encoded[encoded.index(after: i)..<end]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !q.isEmpty { sections.append(q.components(separatedBy: "\n").map { $0.isEmpty ? ">" : "> \($0)" }.joined(separator: "\n")) }
                i = encoded.index(after: end)
            } else {
                let next = encoded[i...].firstIndex(of: ChatTextView.quoteStart) ?? encoded.endIndex
                let body = String(encoded[i..<next]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !body.isEmpty { sections.append(body) }; i = next
            }
        }
        return sections.joined(separator: "\n\n")
    }
    static func formatMessage(draft: String, quotes: [String]) -> String {
        let prefix = quotes.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.map { "\(ChatTextView.quoteStart)\($0)\(ChatTextView.quoteEnd)" }.joined(separator: " ")
        return formatInlineMessage(prefix.isEmpty ? draft : "\(prefix) \(draft)")
    }
    static func extractQuote(_ part: String) -> String? {
        let lines = part.components(separatedBy: "\n")
        guard !lines.isEmpty, lines.allSatisfy({ $0 == ">" || $0.hasPrefix("> ") }) else { return nil }
        return lines.map { $0.hasPrefix("> ") ? String($0.dropFirst(2)) : "" }.joined(separator: "\n")
    }
    @discardableResult private func send(_ overrideText: String? = nil) -> Bool {
        let raw = overrideText ?? s.input, batch = files
        guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !batch.isEmpty else { return false }
        let composed = Self.formatInlineMessage(raw); s.input = ""; files.removeAll { batch.contains($0) }
        Task { if !(await s.send(composed, files: batch)) { s.input = Self.mergeRestoredDraft(raw, current: s.input); files.insert(contentsOf: batch.filter { !files.contains($0) }, at: 0) } }
        return true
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
                    let isErr = t.effectiveNeedsIsError
                    Button { s.open(task: t.id) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack { Tag(text: t.harness); Text(t.title).font(inter(13.5, .semibold)).lineLimit(1) }
                            Text(t.needsSummary.isEmpty ? "Needs your choice" : t.needsSummary).font(inter(13)).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                        .background(isErr ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(isErr ? Ink.alertLine : Ink.honey.opacity(0.42))).contentShape(Rectangle())
                    }.buttonStyle(HandPlain())
                }
            } else if let t = s.task, (t.status == "needs" || (t.status == "queued" && !t.why.isEmpty)), !t.needsSummary.isEmpty, !(s.dashboard && t.hasView && !t.effectiveNeedsIsError) {
                let isErr = t.effectiveNeedsIsError
                VStack(alignment: .leading, spacing: 6) {
                    if isErr {
                        if !t.why.isEmpty { Text(t.why).font(inter(13.5, .medium)).foregroundStyle(Ink.text).lineSpacing(3) }
                        if !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24))) {
                            Text(t.need).font(inter(13)).foregroundStyle(t.why.isEmpty ? Ink.text : Ink.muted).lineSpacing(3)
                        }
                        if t.agentRole != "external" {
                            let alts = s.providers.filter { $0.signedIn && $0.id != shownProviderId }
                            if !alts.isEmpty {
                                HStack(spacing: 6) {
                                    ForEach(alts) { alt in
                                        Button("Switch to \(alt.label) & retry") { s.updateTaskConfig(provider: alt.id, resume: true) }
                                            .buttonStyle(Pill(primary: alt.isDefault))
                                    }
                                }.padding(.top, 2)
                            }
                        }
                    } else {
                        let brief = t.need.isEmpty ? t.why : t.need
                        Text(brief).font(inter(13)).foregroundStyle(Ink.text).lineLimit(2).lineSpacing(3)
                        HStack(spacing: 6) {
                            if !s.dashboard && t.hasView {
                                Button("Choose in Workspace ›") { s.dashboard = true }.buttonStyle(Pill(primary: true))
                            }
                            ForEach(t.clarifyOptions.prefix(3)) { opt in
                                Button(opt.label) { s.answerClarification(task: t.id, option: opt) }
                                    .buttonStyle(Pill(primary: opt.recommended && (s.dashboard || !t.hasView))).help(opt.detail.isEmpty ? opt.label : opt.detail)
                            }
                        }
                    }
                }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                    .background(isErr ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(isErr ? Ink.alertLine : Ink.honey.opacity(0.42)))
            }
            VoiceStatus(target: .composer)
            VStack(spacing: 4) {
                if !files.isEmpty {
                    ScrollView(.horizontal) { HStack { ForEach(Array(files.enumerated()), id: \.offset) { i, url in
                        HStack(alignment: .top) { AttachmentPreview(path: url.path, compact: true); Button { files.remove(at: i) } label: { Image(systemName: "xmark") }.buttonStyle(HandPlain()).help("Remove attachment") }.padding(6).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8))
                    } } }
                }
                ChatEditor(text: $s.input, pendingQuote: $pendingQuote, focusToken: focusToken, submit: { send($0) }, attach: { files.append($0) }, attachmentError: { s.statusNote = "Couldn't read picture" }).frame(height: 74).overlay(alignment: .topLeading) { if s.input.isEmpty { Text(prompt).font(inter(15)).foregroundStyle(Ink.faint).padding(.leading, 5).allowsHitTesting(false) } }
                HStack(spacing: 10) {
                    Button(action: chooseFiles) { Image(systemName: "paperclip") }.buttonStyle(HandPlain()).help("Attach pictures or files")
                    VoiceMic(target: .composer)
                    folderPill
                    modelMenu
                    effortMenu
                    Spacer()
                    Button { _ = send() } label: {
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
                    Button { s.newAgent() } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Detach folder")
                }
            }
            .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 26)
            .background(Ink.hover, in: Capsule())
        }
    }

    private var modelMenu: some View {
        Menu {
            Picker("AI", selection: Binding(get: { shownProviderId }, set: { v in
                if editingTask { s.updateTaskConfig(provider: v) } else { s.provider = v; if v != "codex" && s.effort == "ultra" { s.effort = "max" } }
            })) { ForEach(choices) { Text($0.label).tag($0.id) } }.pickerStyle(.inline).disabled((s.selectedChat ?? 0) < 0)
            Picker("Model", selection: Binding(get: { shownModel }, set: { v in
                if editingTask { s.updateTaskConfig(model: v) } else { s.model = (v == s.defaultModel ? "" : v) }
            })) {
                if shownModelChoices.isEmpty { Text("Loading models…").tag("") }
                ForEach(shownModelChoices, id: \.self) { m in
                    Text(Self.modelOptionLabel(m, defaultModel: shownDefaultModel)).tag(m)
                }
            }.pickerStyle(.inline)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 12, weight: .medium))
                if !modelSummary.isEmpty { Text(modelSummary).font(inter(12.5)) }
            }.foregroundStyle(Ink.muted).frame(height: 28).contentShape(Rectangle())
        }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor().help("AI and model")
    }

    private var effortMenu: some View {
        let opts = s.efforts(for: shownProviderId, model: shownModel)
        return Menu {
            Picker("Effort", selection: Binding(get: { shownEffort.isEmpty ? "default" : shownEffort }, set: { v in
                if editingTask {
                    let retry = s.task?.status == "needs" || s.task?.status == "queued"
                    s.updateTaskConfig(effort: v, resume: retry)
                } else { s.effort = (v == s.defaultEffort ? "default" : v) }
            })) {
                if shownDefaultEffort.isEmpty { Text("Default").tag("default") }
                ForEach(opts, id: \.self) { id in
                    Text(Self.effortOptionLabel(id, defaultEffort: shownDefaultEffort)).tag(id)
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
// MARK: - Folder Audit Plan & Terminal

struct CodebaseAuditView: View {
    let plan: CodebaseAuditPlan
    @ObservedObject var s: IdeStore
    private func kpi(_ label: String, _ value: String, warn: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(inter(11)).foregroundStyle(Ink.faint)
            Text(value).font(inter(14, .semibold)).foregroundStyle(warn ? Ink.honey : Ink.text).lineLimit(1)
        }.padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
    }
    var body: some View {
        PageColumn(maxWidth: 780) {
            Card {
                VStack(alignment: .leading, spacing: 14) {
                    HStack(spacing: 8) {
                        Text("Codebase Audit Plan · \(plan.name)").font(inter(15.5, .semibold))
                        Spacer()
                        IconButton(icon: "xmark", help: "Close audit plan") { s.dismissAuditPlan() }
                    }
                    HStack(spacing: 8) {
                        kpi("Codebase", "\(plan.codeFiles) files · \(plan.totalLoc >= 1000 ? String(format: "%.1fk", Double(plan.totalLoc) / 1000) : "\(plan.totalLoc)") LOC")
                        kpi("Git history", "\(plan.gitCommits) commits")
                        kpi("Tests", "\(plan.testFiles) files · \(plan.hasPropertyTests ? "property" : "0 property")", warn: !plan.hasPropertyTests)
                        kpi("Hotspots", "\(plan.hotspots.count) large · \(plan.findingsTotal) flags", warn: plan.findingsTotal > 0 || !plan.hotspots.isEmpty)
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(plan.steps) { step in
                            Button { s.toggleAuditStep(step.id) } label: {
                                HStack(alignment: .top, spacing: 10) {
                                    Image(systemName: step.enabled ? "checkmark.circle.fill" : "circle").font(.system(size: 16))
                                        .foregroundStyle(step.enabled ? Ink.honey : Ink.faint).padding(.top, 1)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(step.title).font(inter(13.5, .semibold)).foregroundStyle(step.enabled ? Ink.text : Ink.muted)
                                        Text(step.detail).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2)
                                    }
                                    Spacer(minLength: 0)
                                }.padding(10).background(step.enabled ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 10)).contentShape(Rectangle())
                            }.buttonStyle(HandPlain())
                        }
                    }
                    HStack(spacing: 8) {
                        Button("Start audit") { s.startCodebaseAudit() }.buttonStyle(Pill(primary: true)).disabled(!plan.steps.contains(where: \.enabled))
                        Button("Close") { s.dismissAuditPlan() }.buttonStyle(Pill())
                        Spacer()
                        Text("Runs via your active agent and opens an interactive Audit Workspace.").font(inter(11.5)).foregroundStyle(Ink.faint)
                    }
                }.padding(18)
            }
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
