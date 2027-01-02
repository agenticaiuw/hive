#!/bin/sh
# Standalone macOS Swift compiler & unit test harness for HiveWebShell.swift + WebBridge.swift.
set -eu
cd "$(dirname "$0")/../.."
[ "$(uname -s)" = "Darwin" ] || { echo "SKIP: Darwin-only WKWebView shell tests on $(uname -s)"; exit 0; }
testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT INT TERM
for f in apps/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/WebBridgeTests.swift" <<'SWIFT'
import AppKit
import Foundation
import WebKit

@main
struct WebBridgeTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        let fm = FileManager.default
        let webRoot = fm.temporaryDirectory.appendingPathComponent("hive-web-test-\(UUID().uuidString)", isDirectory: true)
        try! fm.createDirectory(at: webRoot.appendingPathComponent("assets", isDirectory: true), withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: webRoot) }
        try! Data("<html></html>".utf8).write(to: webRoot.appendingPathComponent("index.html"))
        try! Data("console.log(1);".utf8).write(to: webRoot.appendingPathComponent("assets/app.js"))
        try! Data("body{}".utf8).write(to: webRoot.appendingPathComponent("assets/style.css"))
        try! Data([0x00, 0x01]).write(to: webRoot.appendingPathComponent("assets/inter.woff2"))
        try! Data([0x89, 0x50]).write(to: webRoot.appendingPathComponent("icon.png"))

        // 1. Static asset URL mapping + path traversal rejection
        let rootHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/")!, webRoot: webRoot)
        precondition(rootHit?.0.lastPathComponent == "index.html" && rootHit?.1 == "text/html; charset=utf-8")
        let idxHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/index.html")!, webRoot: webRoot)
        precondition(idxHit?.0.lastPathComponent == "index.html" && idxHit?.1 == "text/html; charset=utf-8")
        let jsHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/assets/app.js")!, webRoot: webRoot)
        precondition(jsHit?.0.path.hasSuffix("/assets/app.js") == true && jsHit?.1 == "text/javascript; charset=utf-8")
        let cssHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/assets/style.css")!, webRoot: webRoot)
        precondition(cssHit?.0.path.hasSuffix("/assets/style.css") == true && cssHit?.1 == "text/css; charset=utf-8")
        let fontHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/inter.woff2")!, webRoot: webRoot)
        precondition(fontHit?.0.path.hasSuffix("/assets/inter.woff2") == true && fontHit?.1 == "font/woff2")
        let iconHit = HiveAppSchemeHandler.resolveAssetPath(for: URL(string: "hive-app://app/icon.png")!, webRoot: webRoot)
        precondition(iconHit?.0.lastPathComponent == "icon.png" && iconHit?.1 == "image/png")
        for bad in ["hive-app://app/../../etc/passwd", "hive-app://app/assets/../../etc/passwd", "hive-app://app/%2e%2e/%2e%2e/etc/passwd", "hive-app://app/api/state"] {
            precondition(HiveAppSchemeHandler.resolveAssetPath(for: URL(string: bad)!, webRoot: webRoot) == nil, "Must reject \(bad)")
        }

        // 2. Proxy request header forwarding (Range, If-None-Match, Authorization, X-Hive-Tz, body)
        var req = URLRequest(url: URL(string: "hive-app://app/api/files/demo.mp4?raw=1")!)
        req.httpMethod = "GET"
        req.setValue("bytes=0-1023", forHTTPHeaderField: "Range")
        req.setValue("\"etag-42\"", forHTTPHeaderField: "If-None-Match")
        req.setValue("video/mp4", forHTTPHeaderField: "Accept")
        let tz = TimeZone(identifier: "America/Los_Angeles")!
        let proxied = HiveAppSchemeHandler.buildProxyRequest(from: req, base: "https://example.test/", token: "secret-tok", timeZone: tz)
        precondition(proxied?.url?.absoluteString == "https://example.test/api/files/demo.mp4?raw=1")
        precondition(proxied?.value(forHTTPHeaderField: "Authorization") == "Bearer secret-tok")
        precondition(proxied?.value(forHTTPHeaderField: "Range") == "bytes=0-1023")
        precondition(proxied?.value(forHTTPHeaderField: "If-None-Match") == "\"etag-42\"")
        precondition(proxied?.value(forHTTPHeaderField: "X-Hive-Tz") == "America/Los_Angeles")
        precondition(proxied?.value(forHTTPHeaderField: "User-Agent") == "HiveMac/1.0")
        var postReq = URLRequest(url: URL(string: "hive-app://app/api/sessions")!)
        postReq.httpMethod = "POST"; postReq.setValue("application/json", forHTTPHeaderField: "Content-Type")
        postReq.httpBody = Data("{\"prompt\":\"hi\"}".utf8)
        let proxiedPost = HiveAppSchemeHandler.buildProxyRequest(from: postReq, base: "http://127.0.0.1:8790", token: "t1", timeZone: tz)
        precondition(proxiedPost?.httpMethod == "POST" && proxiedPost?.httpBody == postReq.httpBody && proxiedPost?.value(forHTTPHeaderField: "Content-Type") == "application/json")
        let upstream = HTTPURLResponse(url: URL(string: "https://example.test/api/files/demo.mp4")!, statusCode: 206, httpVersion: "HTTP/1.1", headerFields: [
            "Content-Type": "video/mp4", "Content-Range": "bytes 0-1023/2048", "Accept-Ranges": "bytes", "ETag": "\"etag-42\"", "X-Ignored": "drop",
        ])!
        let respHdrs = HiveAppSchemeHandler.filteredResponseHeaders(from: upstream)
        precondition(respHdrs["Content-Range"] == "bytes 0-1023/2048" && respHdrs["Accept-Ranges"] == "bytes" && respHdrs["ETag"] == "\"etag-42\"" && respHdrs["X-Ignored"] == nil)

        // 3. Bootstrap script + 100% bridge.ts RPC coverage
        let boot = HiveWebBridge.bootstrapScript()
        precondition(boot.contains("window.__hiveNativePlatform = \"mac\"") && boot.contains("\"fnDictation\":true") && boot.contains("\"localGitDiff\":true"))
        let bridgeSrc = try! String(contentsOfFile: "apps/ui/src/lib/bridge.ts", encoding: .utf8)
        let re = try! NSRegularExpression(pattern: #"rpc\('([a-zA-Z0-9_.]+)'"#)
        let ns = bridgeSrc as NSString
        var tsMethods: Set<String> = []
        for m in re.matches(in: bridgeSrc, range: NSRange(location: 0, length: ns.length)) { tsMethods.insert(ns.substring(with: m.range(at: 1))) }
        let swiftMethods = HiveWebBridge.supportedMethods()
        let missing = tsMethods.subtracting(swiftMethods)
        precondition(!tsMethods.isEmpty && missing.isEmpty, "Missing RPC methods in WebBridge.swift: \(missing.sorted())")

        // 4. JSON-RPC dispatch + JS literal escaping + localFileRead
        let bridge = HiveWebBridge()
        var results: [Int: (Bool, Any?)] = [:]
        bridge.onResolve = { id, ok, val in results[id] = (ok, val) }
        bridge.dispatch(id: 1, method: "host.info", params: [:])
        precondition(results[1]?.0 == true && (results[1]?.1 as? [String: Any])?["platform"] as? String == "mac")
        bridge.dispatch(id: 2, method: "host.status", params: [:])
        let hostSt = results[2]?.1 as? [String: Any]
        precondition(results[2]?.0 == true && hostSt?["connected"] is Bool && hostSt?["updateInstalling"] is Bool && hostSt?["updateDetail"] is String)
        bridge.dispatch(id: 3, method: "tts.status", params: [:])
        precondition(results[3]?.0 == true && (results[3]?.1 as? [String: Any])?["speaking"] is Bool)
        bridge.dispatch(id: 4, method: "no.such.method", params: [:])
        precondition(results[4]?.0 == false)
        let sample = webRoot.appendingPathComponent("hello.txt")
        try! Data("hello mac bridge".utf8).write(to: sample)
        bridge.dispatch(id: 5, method: "fs.localFileRead", params: ["path": sample.path])
        let deadline = Date().addingTimeInterval(2.0)
        while results[5] == nil && Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(results[5]?.0 == true && (results[5]?.1 as? [String: Any])?["content"] as? String == "hello mac bridge")
        precondition(HiveWebBridge.encodeJSLiteral("a\"b\u{2028}c") == "\"a\\\"b\\u2028c\"")

        // 5. Error logging sanitization, size cap, and WebContent auto-reload rate limit
        let red = HiveErrorLog.sanitize("GET https://x.test/api?key=secret123&token=abc Authorization: Bearer tok_xyz_999")
        precondition(!red.contains("secret123") && !red.contains("tok_xyz_999") && !red.contains("=abc"), "Must redact secrets: \(red)")
        let errLog = fm.temporaryDirectory.appendingPathComponent("hive-errlog-\(UUID().uuidString).log")
        defer { try? fm.removeItem(at: errLog) }
        HiveErrorLog.append(kind: "error", message: "Boom Bearer tok_123", stack: "at f", source: "https://x.test/?key=k1", to: errLog)
        let logged = try! String(contentsOf: errLog, encoding: .utf8)
        precondition(logged.contains("\"kind\":\"error\"") && !logged.contains("tok_123") && !logged.contains("k1"))
        try! Data(repeating: 0x61, count: HiveErrorLog.maxFileBytes + 1024).write(to: errLog)
        HiveErrorLog.append(kind: "error", message: "tail-check", to: errLog)
        let cappedAttrs = try! fm.attributesOfItem(atPath: errLog.path)
        let cappedSize = (cappedAttrs[.size] as? NSNumber)?.intValue ?? 0
        precondition(cappedSize < HiveErrorLog.maxFileBytes && cappedSize > HiveErrorLog.retainBytes, "Unexpected capped size \(cappedSize)")
        let t0 = Date(timeIntervalSince1970: 1000)
        let r1 = HiveWebShellView.Coordinator.shouldAutoReload(timestamps: [], now: t0)
        let r2 = HiveWebShellView.Coordinator.shouldAutoReload(timestamps: r1.updated, now: t0.addingTimeInterval(2))
        let r3 = HiveWebShellView.Coordinator.shouldAutoReload(timestamps: r2.updated, now: t0.addingTimeInterval(4))
        let r4 = HiveWebShellView.Coordinator.shouldAutoReload(timestamps: r3.updated, now: t0.addingTimeInterval(6))
        let r5 = HiveWebShellView.Coordinator.shouldAutoReload(timestamps: r4.updated, now: t0.addingTimeInterval(20))
        precondition(r1.allow && r2.allow && r3.allow && !r4.allow && r5.allow)
        print("PASS: HiveWebShell + HiveWebBridge (\(tsMethods.count) RPC methods verified)")
    }
}
SWIFT
swiftc -warnings-as-errors -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/web-bridge-tests"
"$testdir/web-bridge-tests"
