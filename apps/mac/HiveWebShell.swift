import AppKit
import Foundation
import SwiftUI
import WebKit

/// Serves the bundled Svelte 5 web app under `hive-app://app/` and proxies `/api/*` + `/app/*`
/// with native Bearer auth, timezone headers, ETag forwarding, and HTTP Range (206) streaming.
@MainActor
final class HiveAppSchemeHandler: NSObject, WKURLSchemeHandler {
    nonisolated static let scheme = "hive-app"
    nonisolated static let homeURL = URL(string: "hive-app://app/")!
    nonisolated private static let allowedMethods: Set<String> = ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH"]
    nonisolated private static let forwardRequestHeaders = ["Content-Type", "Accept", "If-None-Match", "Range"]
    nonisolated private static let preservedResponseHeaders = [
        "Content-Type", "Content-Length", "Content-Range", "Accept-Ranges",
        "ETag", "Cache-Control", "Content-Disposition", "Vary",
    ]
    let webRoot: URL
    private var activeTasks: [ObjectIdentifier: (schemeTask: any WKURLSchemeTask, dataTask: URLSessionDataTask)] = [:]

    init(webRoot: URL? = nil) { self.webRoot = webRoot ?? Self.defaultWebRoot(); super.init() }

    nonisolated static func defaultWebRoot() -> URL {
        let fm = FileManager.default
        let candidates = [
            Bundle.main.resourceURL?.appendingPathComponent("web", isDirectory: true),
            URL(fileURLWithPath: fm.currentDirectoryPath).appendingPathComponent("apps/ui/dist", isDirectory: true),
            URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("hive/apps/ui/dist", isDirectory: true),
        ].compactMap { $0 }
        return candidates.first { fm.fileExists(atPath: $0.appendingPathComponent("index.html").path) } ?? candidates[0]
    }

    nonisolated static func mimeType(forPath path: String) -> String {
        switch (path as NSString).pathExtension.lowercased() {
        case "html", "htm": return "text/html; charset=utf-8"
        case "js", "mjs", "cjs": return "text/javascript; charset=utf-8"
        case "css": return "text/css; charset=utf-8"
        case "woff2": return "font/woff2"
        case "woff": return "font/woff"
        case "ttf": return "font/ttf"
        case "png": return "image/png"
        case "jpg", "jpeg": return "image/jpeg"
        case "webp": return "image/webp"
        case "svg": return "image/svg+xml"
        case "ico": return "image/x-icon"
        case "json", "webmanifest": return "application/json; charset=utf-8"
        case "wasm": return "application/wasm"
        default: return "application/octet-stream"
        }
    }

    nonisolated static func isProxyPath(_ path: String) -> Bool {
        guard !path.contains(".."), !path.contains("\\") else { return false }
        return path == "/api" || path.hasPrefix("/api/") || path == "/app" || path.hasPrefix("/app/")
    }

    nonisolated private static func hasTraversal(in url: URL) -> Bool {
        let raw = URLComponents(url: url, resolvingAgainstBaseURL: false)?.percentEncodedPath ?? url.path
        let low = raw.lowercased()
        if low.contains("..") || low.contains("%2e") || low.contains("%2f") || low.contains("%5c") || low.contains("\\") || low.contains("%00") { return true }
        let dec = raw.removingPercentEncoding ?? raw
        return dec.contains("\\") || dec.contains("\0") || dec.split(separator: "/").contains("..")
    }

    nonisolated static func resolveAssetPath(for url: URL, webRoot: URL) -> (URL, String)? {
        guard (url.scheme ?? "").lowercased() == scheme, !hasTraversal(in: url) else { return nil }
        let rawPath = URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? url.path
        guard !isProxyPath(rawPath) else { return nil }
        var rel = rawPath.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if rel.isEmpty { rel = "index.html" }
        let rootStd = webRoot.standardizedFileURL.resolvingSymlinksInPath()
        let prefix = rootStd.path.hasSuffix("/") ? rootStd.path : rootStd.path + "/"
        var cand = rootStd.appendingPathComponent(rel).standardizedFileURL
        guard cand.path.hasPrefix(prefix) else { return nil }
        let fm = FileManager.default
        if rel == "inter.woff2", !fm.fileExists(atPath: cand.path) {
            let alt = rootStd.appendingPathComponent("assets/inter.woff2").standardizedFileURL
            if alt.path.hasPrefix(prefix), fm.fileExists(atPath: alt.path) { cand = alt }
        }
        if fm.fileExists(atPath: cand.path) {
            let real = cand.resolvingSymlinksInPath()
            guard real.path.hasPrefix(prefix) else { return nil }
            cand = real
        }
        return (cand, mimeType(forPath: cand.path))
    }

    nonisolated private static func readBodyData(from req: URLRequest) -> Data? {
        if let body = req.httpBody { return body }
        guard let stream = req.httpBodyStream else { return nil }
        stream.open(); defer { stream.close() }
        var data = Data(), buf = [UInt8](repeating: 0, count: 16_384)
        while stream.hasBytesAvailable { let n = stream.read(&buf, maxLength: buf.count); if n > 0 { data.append(buf, count: n) } else { break } }
        return data
    }

    nonisolated static func buildProxyRequest(from req: URLRequest, base: String, token: String, timeZone: TimeZone = .current) -> URLRequest? {
        guard let origURL = req.url, !hasTraversal(in: origURL) else { return nil }
        let comps = URLComponents(url: origURL, resolvingAgainstBaseURL: false)
        let path = comps?.path ?? origURL.path, method = (req.httpMethod ?? "GET").uppercased()
        guard isProxyPath(path), allowedMethods.contains(method) else { return nil }
        let cleanBase = base.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard cleanBase.hasPrefix("http://") || cleanBase.hasPrefix("https://") else { return nil }
        let encPath = comps?.percentEncodedPath ?? path
        let encQuery = comps?.percentEncodedQuery.flatMap { $0.isEmpty ? nil : "?\($0)" } ?? ""
        guard let targetURL = URL(string: cleanBase + encPath + encQuery) else { return nil }
        var out = URLRequest(url: targetURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 60)
        out.httpMethod = method
        if !token.isEmpty { out.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        out.setValue("HiveMac/1.0", forHTTPHeaderField: "User-Agent")
        out.setValue(timeZone.identifier, forHTTPHeaderField: "X-Hive-Tz")
        out.setValue("\(timeZone.secondsFromGMT() / 60)", forHTTPHeaderField: "X-Hive-Tz-Offset")
        for h in forwardRequestHeaders { if let v = req.value(forHTTPHeaderField: h), !v.isEmpty { out.setValue(v, forHTTPHeaderField: h) } }
        if method != "GET" && method != "HEAD", let body = readBodyData(from: req) { out.httpBody = body }
        return out
    }

    nonisolated static func filteredResponseHeaders(from response: HTTPURLResponse) -> [String: String] {
        var hdrs: [String: String] = [:]
        for name in preservedResponseHeaders { if let v = response.value(forHTTPHeaderField: name), !v.isEmpty { hdrs[name] = v } }
        return hdrs
    }

    func webView(_ webView: WKWebView, start urlSchemeTask: WKURLSchemeTask) {
        guard let url = urlSchemeTask.request.url else { urlSchemeTask.didFailWithError(URLError(.badURL)); return }
        let path = URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? url.path
        if Self.isProxyPath(path) { proxyRequest(for: urlSchemeTask, url: url) } else { serveStaticAsset(for: urlSchemeTask, url: url) }
    }

    func webView(_ webView: WKWebView, stop urlSchemeTask: WKURLSchemeTask) {
        if let entry = activeTasks.removeValue(forKey: ObjectIdentifier(urlSchemeTask)) { entry.dataTask.cancel() }
    }

    private func serveStaticAsset(for task: WKURLSchemeTask, url: URL) {
        guard let (fileURL, mime) = Self.resolveAssetPath(for: url, webRoot: webRoot), let data = try? Data(contentsOf: fileURL) else {
            respond(to: task, url: url, status: 404, headers: ["Content-Type": "text/plain; charset=utf-8"], data: Data("Not Found".utf8)); return
        }
        let cache = fileURL.lastPathComponent == "index.html" ? "no-cache" : "public, max-age=3600"
        respond(to: task, url: url, status: 200, headers: ["Content-Type": mime, "Content-Length": "\(data.count)", "Cache-Control": cache], data: data)
    }

    private func proxyRequest(for task: WKURLSchemeTask, url: URL) {
        guard let node = IdeStore.shared.node, let proxyReq = Self.buildProxyRequest(from: task.request, base: node.base, token: node.token) else {
            let body = Data("{\"error\":\"Hive Server is unavailable.\"}".utf8)
            respond(to: task, url: url, status: 503, headers: ["Content-Type": "application/json; charset=utf-8", "Content-Length": "\(body.count)"], data: body); return
        }
        let key = ObjectIdentifier(task)
        let dataTask = URLSession.shared.dataTask(with: proxyReq) { [weak self] data, response, error in
            DispatchQueue.main.async {
                guard let self, let entry = self.activeTasks.removeValue(forKey: key) else { return }
                if let error { entry.schemeTask.didFailWithError(error); return }
                guard let http = response as? HTTPURLResponse else { entry.schemeTask.didFailWithError(URLError(.badServerResponse)); return }
                self.respond(to: entry.schemeTask, url: url, status: http.statusCode, headers: Self.filteredResponseHeaders(from: http), data: data ?? Data())
            }
        }
        activeTasks[key] = (task, dataTask)
        dataTask.resume()
    }

    private func respond(to task: WKURLSchemeTask, url: URL, status: Int, headers: [String: String], data: Data) {
        guard let resp = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers) else {
            task.didFailWithError(URLError(.resourceUnavailable)); return
        }
        task.didReceive(resp); if !data.isEmpty { task.didReceive(data) }; task.didFinish()
    }
}

private final class HiveShellWebView: WKWebView {
    override func mouseDown(with event: NSEvent) {
        if let w = window, !w.styleMask.contains(.fullScreen) {
            let loc = event.locationInWindow, topDist = w.frame.height - loc.y
            let inSidebarDragGutter = loc.x >= 78 && loc.x < 220 && topDist >= 0 && topDist <= 36
            let inTopEdgeStrip = loc.x >= 220 && topDist >= 0 && topDist <= 8
            if inSidebarDragGutter || inTopEdgeStrip {
                if event.clickCount == 2 { w.performZoom(nil) } else { w.performDrag(with: event) }
                return
            }
        }
        super.mouseDown(with: event)
    }
}

enum HiveErrorLog {
    static let handlerName = "hiveErrorLog"
    static let maxFileBytes = 256 * 1024
    static let retainBytes = 128 * 1024
    static var logURL: URL {
        URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".config/hive/web-errors.log")
    }
    private static let queue = DispatchQueue(label: "app.hive.web-error-log", qos: .utility)

    static func sanitize(_ raw: String, limit: Int = 1800) -> String {
        var s = raw.replacingOccurrences(of: #"(?i)bearer\s+[A-Za-z0-9._~+/=-]+"#, with: "Bearer [redacted]", options: .regularExpression)
        s = s.replacingOccurrences(of: #"(?i)([?&](?:key|token|owner[_-]?key)=)[^&\s#]+"#, with: "$1[redacted]", options: .regularExpression)
        return s.count > limit ? String(s.prefix(limit)) + "…" : s
    }

    static func append(kind: String, message: String, stack: String = "", source: String = "", to url: URL = logURL) {
        let entry: [String: String] = [
            "at": ISO8601DateFormatter().string(from: Date()),
            "kind": sanitize(kind, limit: 80),
            "msg": sanitize(message, limit: 900),
            "stack": sanitize(stack, limit: 900),
            "src": sanitize(source, limit: 240),
        ]
        guard let line = safeJSONString(entry, options: [.sortedKeys]) else { return }
        let bytes = Data((line + "\n").utf8)
        queue.sync {
            let fm = FileManager.default
            try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            if fm.fileExists(atPath: url.path),
               let attrs = try? fm.attributesOfItem(atPath: url.path),
               let size = (attrs[.size] as? NSNumber)?.intValue,
               size >= maxFileBytes,
               let old = try? Data(contentsOf: url) {
                let tail = old.suffix(retainBytes)
                var out = Data(tail)
                out.append(bytes)
                try? out.write(to: url, options: .atomic)
                return
            }
            if !fm.fileExists(atPath: url.path) {
                try? bytes.write(to: url, options: .atomic)
                return
            }
            if let fh = try? FileHandle(forWritingTo: url) {
                defer { try? fh.close() }
                _ = try? fh.seekToEnd()
                try? fh.write(contentsOf: bytes)
            }
        }
    }

    static func errorTrapScript() -> String {
        """
        (() => {
          if (window.__hiveErrorTrapInstalled) return;
          window.__hiveErrorTrapInstalled = true;
          const post = (kind, msg, stack, src) => {
            try { window.webkit?.messageHandlers?.\(handlerName)?.postMessage({ kind, message: String(msg || ''), stack: String(stack || ''), source: String(src || location.hash || '') }); } catch {}
          };
          window.addEventListener('error', (ev) => {
            const err = ev && ev.error;
            post('error', (ev && ev.message) || (err && err.message) || 'Uncaught error', err && err.stack, (ev && ev.filename) ? `${ev.filename}:${ev.lineno || 0}:${ev.colno || 0}` : '');
          });
          window.addEventListener('unhandledrejection', (ev) => {
            const r = ev && ev.reason;
            post('unhandledrejection', (r && r.message) || String(r || 'Unhandled rejection'), r && r.stack, location.hash || '');
          });
          const origErr = console.error;
          console.error = (...args) => {
            try { post('console.error', args.map((a) => (a && a.message) ? a.message : (typeof a === 'string' ? a : JSON.stringify(a))).join(' ').slice(0, 900), args.find((a) => a && a.stack)?.stack || '', location.hash || ''); } catch {}
            return origErr.apply(console, args);
          };
        })();
        """
    }
}

private final class HiveErrorLogHandler: NSObject, WKScriptMessageHandler {
    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.name == HiveErrorLog.handlerName, let body = message.body as? [String: Any] else { return }
        HiveErrorLog.append(
            kind: (body["kind"] as? String) ?? "js",
            message: (body["message"] as? String) ?? "",
            stack: (body["stack"] as? String) ?? "",
            source: (body["source"] as? String) ?? ""
        )
    }
}

struct HiveWebShellView: NSViewRepresentable {
    var bridge: HiveWebBridge = .shared
    var webRoot: URL? = nil

    func makeCoordinator() -> Coordinator { Coordinator(bridge: bridge, webRoot: webRoot) }

    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.setURLSchemeHandler(context.coordinator.schemeHandler, forURLScheme: HiveAppSchemeHandler.scheme)
        cfg.userContentController.add(bridge, name: HiveWebBridge.handlerName)
        cfg.userContentController.add(context.coordinator.errorLogHandler, name: HiveErrorLog.handlerName)
        cfg.userContentController.addUserScript(WKUserScript(source: HiveErrorLog.errorTrapScript(), injectionTime: .atDocumentStart, forMainFrameOnly: true))
        cfg.userContentController.addUserScript(WKUserScript(source: HiveWebBridge.bootstrapScript(), injectionTime: .atDocumentStart, forMainFrameOnly: true))
        cfg.userContentController.addUserScript(WKUserScript(source: MediaSupport.mediaScript, injectionTime: .atDocumentEnd, forMainFrameOnly: false))
        cfg.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { cfg.preferences.isElementFullscreenEnabled = true }
        let view = HiveShellWebView(frame: .zero, configuration: cfg)
        if #available(macOS 13.3, *) { view.isInspectable = true }
        view.navigationDelegate = context.coordinator; view.uiDelegate = context.coordinator
        view.setValue(false, forKey: "drawsBackground")
        if #available(macOS 12, *) { view.underPageBackgroundColor = NSColor(srgbRed: 14.0 / 255.0, green: 15.0 / 255.0, blue: 18.0 / 255.0, alpha: 1) }
        bridge.attach(webView: view)
        view.load(URLRequest(url: HiveAppSchemeHandler.homeURL))
        return view
    }

    func updateNSView(_ nsView: WKWebView, context: Context) { bridge.attach(webView: nsView) }

    static func dismantleNSView(_ nsView: WKWebView, coordinator: Coordinator) {
        nsView.stopLoading(); nsView.navigationDelegate = nil; nsView.uiDelegate = nil
        nsView.configuration.userContentController.removeScriptMessageHandler(forName: HiveWebBridge.handlerName)
        nsView.configuration.userContentController.removeScriptMessageHandler(forName: HiveErrorLog.handlerName)
        nsView.configuration.userContentController.removeAllUserScripts()
        coordinator.bridge.detach(webView: nsView)
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate {
        let bridge: HiveWebBridge
        let schemeHandler: HiveAppSchemeHandler
        fileprivate let errorLogHandler = HiveErrorLogHandler()
        private var reloadTimestamps: [Date] = []
        init(bridge: HiveWebBridge, webRoot: URL?) { self.bridge = bridge; self.schemeHandler = HiveAppSchemeHandler(webRoot: webRoot) }

        nonisolated static func shouldAutoReload(timestamps: [Date], now: Date = Date(), maxReloads: Int = 3, window: TimeInterval = 15) -> (allow: Bool, updated: [Date]) {
            let recent = timestamps.filter { now.timeIntervalSince($0) < window }
            guard recent.count < maxReloads else { return (false, recent) }
            return (true, recent + [now])
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            let decision = Self.shouldAutoReload(timestamps: reloadTimestamps)
            reloadTimestamps = decision.updated
            HiveErrorLog.append(kind: "webcontent_terminated", message: "WKWebView WebContent terminated; autoReload=\(decision.allow)", source: webView.url?.absoluteString ?? "")
            if decision.allow { webView.load(URLRequest(url: HiveAppSchemeHandler.homeURL)) }
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
            let ns = error as NSError
            if ns.code != NSURLErrorCancelled { HiveErrorLog.append(kind: "nav_fail", message: ns.localizedDescription, source: webView.url?.absoluteString ?? "") }
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            let ns = error as NSError
            if ns.code != NSURLErrorCancelled { HiveErrorLog.append(kind: "provisional_nav_fail", message: ns.localizedDescription, source: webView.url?.absoluteString ?? "") }
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = navigationAction.request.url else { return .cancel }
            let sc = (url.scheme ?? "").lowercased()
            if sc == HiveAppSchemeHandler.scheme || sc == "about" || sc == "blob" || sc == "data" { return .allow }
            if navigationAction.targetFrame?.isMainFrame == false { return .allow }
            if sc == "http" || sc == "https" || sc == "mailto" { NSWorkspace.shared.open(url) }
            return .cancel
        }

        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let u = navigationAction.request.url, ["http", "https", "mailto"].contains((u.scheme ?? "").lowercased()) { NSWorkspace.shared.open(u) }
            return nil
        }

        func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
            let p = NSOpenPanel(); p.canChooseFiles = true; p.canChooseDirectories = parameters.allowsDirectories; p.allowsMultipleSelection = parameters.allowsMultipleSelection
            let done: (NSApplication.ModalResponse) -> Void = { completionHandler($0 == .OK ? p.urls : nil) }
            if let w = webView.window { p.beginSheetModal(for: w, completionHandler: done) } else { p.begin(completionHandler: done) }
        }

        func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType, decisionHandler: @escaping (WKPermissionDecision) -> Void) {
            decisionHandler(origin.protocol.lowercased() == HiveAppSchemeHandler.scheme ? .grant : .deny)
        }
    }
}
