// HivePhone XCTest runner: XCUITest automation driver, WDA-compatible HTTP handler, accessibility Tree, and simulator Probe.
import CoreGraphics
import Foundation
import notify
import UIKit
import XCTest
@testable import HiveApp

final class HivePhone: XCTestCase {
    static let smoke = ProcessInfo.processInfo.environment["HIVE_SMOKE"] != nil
    override func setUp() { continueAfterFailure = true }
    override func record(_ issue: XCTIssue) { if Runner.shared.inCall || !HivePhone.smoke { Runner.shared.failed(issue.compactDescription) } else { super.record(issue) } }

    func testRun() throws {
        try XCTSkipIf(HivePhone.smoke, "the smoke test runs instead")
        var retry = true
        let obs = NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in retry = true }
        while true {
            if retry {
                retry = false; Link.shared.control = "Allow phone control in Apple’s authorization prompt."
                let ok = HiveEnableAutomation(); retry = false
                if ok { break }
                Link.shared.control = "Phone control wasn’t authorized. Return to Hive to try again."
            }
            _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.5))
        }
        NotificationCenter.default.removeObserver(obs)
        if UIApplication.shared.applicationState != .active { XCUIApplication(bundleIdentifier: Bundle.main.bundleIdentifier ?? "").activate() }
        let probe = ProcessInfo.processInfo.environment["HIVE_PROBE"] != nil
        Link.shared.calls = Runner.shared.handle
        if probe { Probe.icon() }
        while true { _ = RunLoop.main.run(mode: .default, before: .distantFuture) }
    }

    func testSmoke() throws {
        try XCTSkipUnless(HivePhone.smoke, "only for build.sh test")
        let exp = expectation(description: "control releases the main queue")
        DispatchQueue.main.async {
            Link.performControl {
                var ok = false; DispatchQueue.main.async { ok = true }
                let dl = Date(timeIntervalSinceNow: 2)
                while !ok && Date() < dl { _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01)) }
                XCTAssertTrue(ok); exp.fulfill()
            }
        }
        wait(for: [exp], timeout: 4)
        func call(_ m: String, _ p: String, _ b: [String: Any]? = nil, _ want: Int = 200) -> [String: Any] {
            var out: (Int, String)?
            let body = b.flatMap { JSONSerialization.isValidJSONObject($0) ? (try? JSONSerialization.data(withJSONObject: $0)) : nil }.map { String(decoding: $0, as: UTF8.self) } ?? ""
            let sem = DispatchSemaphore(value: 0)
            Runner.shared.handle(m, p, body) { out = ($0, $1); sem.signal() }
            _ = sem.wait(timeout: .now() + 15)
            XCTAssertEqual(out?.0, want, "\(m) \(p): \(out.map { String($0.1.prefix(300)) } ?? "no answer")")
            return (out.flatMap { try? JSONSerialization.jsonObject(with: Data($0.1.utf8)) } as? [String: Any]) ?? [:]
        }
        func shot(_ n: String) { let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot()); a.name = n; a.lifetime = .keepAlways; add(a) }
        func spin(_ s: TimeInterval) { RunLoop.main.run(until: Date().addingTimeInterval(s)) }
        func front() -> String? { (call("GET", "/wda/activeAppInfo")["value"] as? [String: Any])?["bundleId"] as? String }
        func note(_ s: String) { let a = XCTAttachment(string: Probe.log(s, "smoke")); a.name = s; a.lifetime = .keepAlways; add(a) }
        Dashboard.show(); Dashboard.preview(); spin(2); note("started by xcodebuild")
        let edge = "https://hive-edge.example.workers.dev", tok = String(repeating: "t", count: 40)
        XCTAssertEqual(Pairing.parseTicket("\(edge)#secret123456"), Ticket(url: edge, code: "secret123456"))
        XCTAssertEqual(Pairing.parseTicket("\(edge)?code=abc"), Ticket(url: edge, code: "abc"))
        XCTAssertEqual(Pairing.parseTicket("http://127.0.0.1:8790#localcode"), Ticket(url: "http://127.0.0.1:8790", code: "localcode"))
        XCTAssertNil(Pairing.parseTicket("hive://short#code"))
        XCTAssertNil(Pairing.parseTicket("ftp://hive.example.com"))
        let p = Pairing.checked(["url": edge, "token": tok])
        XCTAssertEqual(p?.url, edge)
        XCTAssertEqual(p?.label, "hive-edge.example.workers.dev")
        XCTAssertNil(Pairing.checked(["url": "ws://hive.example.com/phone/device", "token": tok]))
        XCTAssertEqual(Pairing.parseTicket("hive://connect?ticket=https%3A%2F%2Fhive-edge.example.workers.dev%23deep123"), Ticket(url: edge, code: "deep123"))
        XCTAssertTrue(Pairing.isLegacyPeerURL("iroh:14f25afd0000") && Pairing.isLegacyPeerURL("hive://short#code") && !Pairing.isLegacyPeerURL(edge))
        XCTAssertTrue(Pairing.isLoopbackURL("http://127.0.0.1:8790") && Pairing.isLoopbackURL("http://localhost:8790") && !Pairing.isLoopbackURL(edge))
        XCTAssertNil(Pairing.checked(["url": "http://127.0.0.1:8790", "token": tok], allowLoopback: false))
        XCTAssertEqual(Pairing.canonicalURL(fromStatus: 410, headers: [:], body: ["moved_to": "https://moved.example.workers.dev"], currentURL: edge, allowLoopback: false), "https://moved.example.workers.dev")
        XCTAssertEqual(Pairing.canonicalURL(fromStatus: 200, headers: ["X-Hive-Edge-URL": edge], body: [:], currentURL: "http://192.168.1.5:8790", allowLoopback: false), edge)
        XCTAssertEqual(Pairing.canonicalURL(fromStatus: 200, headers: [:], body: ["address": edge], currentURL: "http://192.168.1.5:8790", allowLoopback: false), edge)
        XCTAssertNil(Pairing.canonicalURL(fromStatus: 200, headers: [:], body: ["address": "http://127.0.0.1:8790"], currentURL: edge, allowLoopback: false))
        verifyPairingStoreMigration(edge: edge, tok: tok)
        var controlTriggered = 0
        let prevHandler = Link.shared.onRequestPhoneControl
        Link.shared.onRequestPhoneControl = { controlTriggered += 1 }
        XCTAssertTrue(Link.shared.handleOpenURL(URL(string: "hive://phone-control")!))
        XCTAssertTrue(Link.shared.handleOpenURL(URL(string: "hive://automation/start")!))
        XCTAssertEqual(controlTriggered, 2)
        Link.shared.onRequestPhoneControl = prevHandler
        verifyKeepAliveBackoffAndAuthSelfHeal()
        let sid = call("GET", "/status")["sessionId"] as? String ?? ""
        XCTAssertFalse(sid.isEmpty)
        XCTAssertGreaterThan((Data(base64Encoded: call("GET", "/screenshot")["value"] as? String ?? "") ?? Data()).count, 24)
        let size = call("GET", "/session/\(sid)/window/size")["value"] as? [String: Any]
        XCTAssertGreaterThan(size?["width"] as? Int ?? 0, 0)
        XCTAssertEqual(call("GET", "/wda/locked")["value"] as? Bool, false)
        XCTAssertFalse((call("GET", "/wda/device/info")["value"] as? [String: Any])?["uuid"] as? String ?? "" == "")
        _ = call("GET", "/session/nope/source", nil, 404); _ = call("GET", "/nothing", nil, 404)
        _ = call("POST", "/session/\(sid)/wda/apps/activate", ["bundleId": "com.apple.Preferences"]); spin(2)
        XCTAssertEqual(front(), "com.apple.Preferences"); note("Settings in front (an agent's action)")
        let src = call("GET", "/session/\(sid)/source")["value"] as? String ?? ""
        XCTAssertTrue(src.contains("<XCUIElementTypeApplication"), String(src.prefix(300)))
        XCTAssertFalse((call("POST", "/session/\(sid)/elements", ["using": "predicate string", "value": "type == 'XCUIElementTypeStaticText' AND visible == 1"])["value"] as? [Any] ?? []).isEmpty)
        _ = call("POST", "/session/\(sid)/elements", ["using": "predicate string", "value": "this is (( not a predicate"], 400)
        let (w, h) = (CGFloat(size?["width"] as? Int ?? 0), CGFloat(size?["height"] as? Int ?? 0))
        _ = call("POST", "/session/\(sid)/actions", ["actions": [["type": "pointer", "id": "finger", "parameters": ["pointerType": "touch"], "actions": [
            ["type": "pointerMove", "duration": 0, "x": w / 2, "y": h * 0.7], ["type": "pointerDown", "button": 0],
            ["type": "pointerMove", "duration": 300, "x": w / 2, "y": h * 0.3], ["type": "pointerUp", "button": 0]]]]])
        shot("Settings, swiped")
        let fields = call("POST", "/session/\(sid)/elements", ["using": "class name", "value": "XCUIElementTypeSearchField"])["value"] as? [[String: String]] ?? []
        if let f = fields.first?["ELEMENT"] {
            let frame = XCUIApplication(bundleIdentifier: "com.apple.Preferences").searchFields.firstMatch.frame
            let began = Date()
            _ = call("POST", "/session/\(sid)/actions", ["actions": [["type": "pointer", "id": "finger", "parameters": ["pointerType": "touch"], "actions": [
                ["type": "pointerMove", "duration": 0, "x": frame.midX, "y": frame.midY], ["type": "pointerDown", "button": 0], ["type": "pointerUp", "button": 0]]]]])
            XCTAssertLessThan(Date().timeIntervalSince(began), 10, "tapping another app must return promptly")
            XCTAssertFalse((call("GET", "/session/\(sid)/source")["value"] as? String ?? "").isEmpty)
            _ = call("POST", "/session/\(sid)/element/\(f)/value", ["value": ["Wi"]])
            _ = call("POST", "/session/\(sid)/wda/keys", ["value": ["-", "F", "i"]]); shot("Settings, typed")
        }
        _ = call("POST", "/wda/homescreen", [:]); spin(2); XCTAssertEqual(front(), Runner.springboard); note("home screen (an agent's action)")
        XCUIApplication(bundleIdentifier: Bundle.main.bundleIdentifier ?? "").activate(); spin(3); note("back in front via XCUIApplication.activate()")
        XCTAssertGreaterThan(Dashboard.reloadFrame.width, 20, "Reload isn't laid out: \(Dashboard.reloadFrame)")
        XCTAssertGreaterThan(Dashboard.webFrame.height, 200, "the web view isn't laid out: \(Dashboard.webFrame)")
        Probe.tapReload(); spin(1); note("after a tap on Reload")
        XCTAssertEqual(Dashboard.taps, 1, "Hive's window didn't take the tap")
    }

    private func verifyPairingStoreMigration(edge: String, tok: String) {
        final class MemKC: PairingKeychain {
            var map: [String: Data] = [:]
            func read(account: String) -> Data? { map[account] }
            func write(_ data: Data, account: String) { map[account] = data }
            func delete(account: String) { map.removeValue(forKey: account) }
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("hive-pair-\(UUID().uuidString)")
        let file = dir.appendingPathComponent("phone-relay.json")
        let suite = "hive.test.\(UUID().uuidString)", defs = UserDefaults(suiteName: suite)!
        defer { defs.removePersistentDomain(forName: suite); try? FileManager.default.removeItem(at: dir) }
        let kc = MemKC(), store = PairingStore(savedFile: file, defaults: defs, keychain: kc, allowLoopback: false)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        // 1. Legacy iroh payload with no HTTPS fallback clears dead file, preserves token, and flags .legacyIroh.
        try? safeJSONData(["endpointId": String(repeating: "a", count: 64), "token": tok])?.write(to: file)
        let r1 = store.loadAndMigrate()
        XCTAssertNil(r1.pairing); XCTAssertEqual(r1.migrationReason, .legacyIroh); XCTAssertEqual(r1.preservedToken, tok)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        // 2. Save HTTPS Edge URL + token -> survives Documents wipe via Keychain/UserDefaults.
        store.save(Pairing(url: edge, token: tok))
        try? FileManager.default.removeItem(at: file)
        let r2 = store.loadAndMigrate()
        XCTAssertEqual(r2.pairing, Pairing(url: edge, token: tok)); XCTAssertNil(r2.migrationReason)
        // 3. Overwriting Documents with 127.0.0.1 on physical device auto-recovers saved HTTPS Edge URL + fresh token.
        let tok2 = String(repeating: "b", count: 44)
        try? safeJSONData(["url": "http://127.0.0.1:8790", "token": tok2])?.write(to: file)
        let r3 = store.loadAndMigrate()
        XCTAssertEqual(r3.pairing, Pairing(url: edge, token: tok2)); XCTAssertNil(r3.migrationReason)
        // 4. Legacy iroh file auto-migrates immediately when Managed App Config supplies an HTTPS Edge URL.
        store.clear(); kc.map.removeAll(); defs.removeObject(forKey: PairingStore.edgeKey)
        defs.set(["edge_url": edge], forKey: PairingStore.managedKey)
        try? safeJSONData(["url": "iroh:14f25afd0000", "token": tok])?.write(to: file)
        let r4 = store.loadAndMigrate()
        XCTAssertEqual(r4.pairing, Pairing(url: edge, token: tok)); XCTAssertNil(r4.migrationReason)
        // 5. Developer pairing plist survives Documents container deletion via Keychain backup & Managed App Config OTA restore.
        let devPlist = try! PropertyListSerialization.data(fromPropertyList: [
            "private_key": Data(repeating: 0x11, count: 32),
            "public_key": Data(repeating: 0x22, count: 32),
            "identifier": "12345678-1234-1234-1234-1234567890AB",
        ], format: .binary, options: 0)
        store.saveDeveloperPairing(devPlist, udid: "00008140-001251EE0E80801C")
        let loadedDev = store.loadDeveloperPairing()
        XCTAssertEqual(loadedDev?.data, devPlist)
        XCTAssertEqual(loadedDev?.udid, "00008140-001251EE0E80801C")

        // 6. Managed App Config delivers developer_pairing_b64 + auto_start_phone_control OTA and rejects malformed plists.
        kc.map.removeAll()
        defs.set([
            "edge_url": edge,
            PairingStore.devPairingB64Key: Data("not-a-plist".utf8).base64EncodedString(),
            PairingStore.autoStartManagedKey: true,
        ], forKey: PairingStore.managedKey)
        XCTAssertNil(store.loadManagedDeveloperPairing())
        XCTAssertEqual(store.loadManagedAutoStart(), true)
        defs.set([
            "edge_url": edge,
            PairingStore.devPairingB64Key: devPlist.base64EncodedString(),
            PairingStore.devPairingUdidKey: "00008140-001251EE0E80801C",
            PairingStore.autoStartManagedKey: "true",
        ], forKey: PairingStore.managedKey)
        let managedDev = store.loadManagedDeveloperPairing()
        XCTAssertEqual(managedDev?.data, devPlist)
        XCTAssertEqual(managedDev?.udid, "00008140-001251EE0E80801C")
        XCTAssertEqual(store.loadDeveloperPairing()?.data, devPlist)
        XCTAssertEqual(store.loadManagedAutoStart(), true)
    }

    private func verifyKeepAliveBackoffAndAuthSelfHeal() {
        // 1. Reconnect backoff cap <= 15s (min(15, 1 << min(retry, 4)) instead of 45s when calls == nil && httpConnected).
        for r in 0...8 {
            let idleDelay = Link.reconnectDelay(retry: r, pcActive: false, refused: false, httpConnected: true)
            XCTAssertEqual(idleDelay, min(15, 1 << min(r, 4)))
            XCTAssertLessThanOrEqual(idleDelay, 15)
            XCTAssertLessThanOrEqual(Link.reconnectDelay(retry: r, pcActive: false, refused: false, httpConnected: false), 15)
            XCTAssertLessThanOrEqual(Link.reconnectDelay(retry: r, pcActive: true, refused: false, httpConnected: true), 10)
        }
        XCTAssertEqual(Link.reconnectDelay(retry: 0, pcActive: false, refused: true, httpConnected: false), 60)

        // 2. BackgroundKeepAlive activates whenever Link.shared.calls != nil (yielding to WakeWordListener).
        let prevCalls = Link.shared.calls
        defer { Link.shared.calls = prevCalls }
        Link.shared.setPairingKeepAlive(false)
        Link.shared.calls = nil
        XCTAssertFalse(BackgroundKeepAlive.shared.active)
        Link.shared.calls = Runner.shared.handle
        XCTAssertEqual(BackgroundKeepAlive.shared.active, !WakeWordListener.shared.active)
        Link.shared.calls = nil
        XCTAssertFalse(BackgroundKeepAlive.shared.active)

        // 3. Code-41 ("Not authorized for performing UI testing actions") re-auth retry hook runs once and retries once.
        let prevEnable = Runner.shared.enableAutomation
        let prevOverride = Runner.shared.overrideAnswer
        defer { Runner.shared.enableAutomation = prevEnable; Runner.shared.overrideAnswer = prevOverride }
        var reauthCalls = 0, attempts = 0
        Runner.shared.enableAutomation = { reauthCalls += 1; return true }
        Runner.shared.overrideAnswer = { _, _, _ in
            attempts += 1
            if attempts == 1 {
                Runner.shared.failed("Error Domain=com.apple.dt.XCTest.XCUITestErrorDomain Code=41 \"Not authorized for performing UI testing actions.\"")
                return (200, NSNull())
            }
            return (200, ["healed": true])
        }
        var healedOut: (Int, String)?
        Runner.shared.handle("POST", "/wda/homescreen", "{}") { healedOut = ($0, $1) }
        XCTAssertEqual(healedOut?.0, 200)
        XCTAssertEqual(reauthCalls, 1)
        XCTAssertEqual(attempts, 2)
        let healedVal = (healedOut.flatMap { try? JSONSerialization.jsonObject(with: Data($0.1.utf8)) } as? [String: Any])?["value"] as? [String: Any]
        XCTAssertEqual(healedVal?["healed"] as? Bool, true)

        // Persistent Code-41 retries only once (never infinite-loops) and returns 500 error.
        reauthCalls = 0; attempts = 0
        Runner.shared.overrideAnswer = { _, _, _ in
            attempts += 1
            return (500, ["error": "unknown error", "message": "Not authorized for performing UI testing actions (Code=41)", "traceback": ""])
        }
        var failOut: (Int, String)?
        Runner.shared.handle("GET", "/source", "") { failOut = ($0, $1) }
        XCTAssertEqual(failOut?.0, 500)
        XCTAssertEqual(reauthCalls, 1)
        XCTAssertEqual(attempts, 2)
    }
}

final class Runner {
    static let shared = Runner(), springboard = "com.apple.springboard"
    static let system = ["com.apple.mobilesafari", "com.apple.Preferences", "com.apple.MobileSMS", "com.apple.mobilemail", "com.apple.mobileslideshow", "com.apple.camera", "com.apple.Maps", "com.apple.mobilenotes", "com.apple.mobilecal", "com.apple.reminders", "com.apple.AppStore", "com.apple.mobilephone", "com.apple.facetime", "com.apple.Music", "com.apple.weather", "com.apple.mobiletimer", "com.apple.DocumentsApp", "com.apple.Health", "com.apple.Passbook", "com.apple.MobileAddressBook", "com.apple.shortcuts", "com.apple.Home", "com.apple.calculator"]
    struct Found { let bundle: String; let type: UInt; let name: String; let frame: CGRect }
    private static let screenshotQueue = DispatchQueue(label: "app.hive.screenshot", qos: .utility)
    private var session = UUID().uuidString, found: [String: Found] = [:], queue: [(String, String, String, (Int, String) -> Void)] = [], busy = false, failure: String?, stale = Set<String>()
    private(set) var inCall = false
    var enableAutomation: () -> Bool = { HiveEnableAutomation() }
    var overrideAnswer: ((String, String, String) -> (Int, Any))?

    static func isUnauthorizedAutomationError(_ msg: String) -> Bool {
        let low = msg.lowercased()
        return low.contains("not authorized for performing ui testing actions") || low.contains("code=41") || low.contains("code: 41")
    }

    func failed(_ msg: String) { if failure == nil { failure = msg } }
    func handle(_ m: String, _ p: String, _ b: String, reply: @escaping (Int, String) -> Void) {
        queue.append((m, p, b, reply)); guard !busy else { return }; busy = true
        while !queue.isEmpty {
            let (m, p, b, r) = queue.removeFirst()
            if overrideAnswer == nil, let img = captureScreenshotIfRequested(m, p) {
                let sid = session, failMsg = failure
                if let errMsg = failMsg, Runner.isUnauthorizedAutomationError(errMsg) {
                    _ = enableAutomation()
                    let retryImg = captureScreenshotIfRequested(m, p)
                    let retryFail = failure
                    Runner.screenshotQueue.async {
                        let (st, val) = retryFail.map { Runner.fail(500, "unknown error", $0) } ?? retryImg.map(Runner.encodeScreenshot) ?? Runner.fail(500, "unknown error", errMsg)
                        r(st, safeJSONString(["value": val, "sessionId": sid]) ?? "")
                    }
                } else {
                    Runner.screenshotQueue.async {
                        let (st, val) = failMsg.map { Runner.fail(500, "unknown error", $0) } ?? Runner.encodeScreenshot(img)
                        r(st, safeJSONString(["value": val, "sessionId": sid]) ?? "")
                    }
                }
                continue
            }
            let run = overrideAnswer ?? { [unowned self] m, p, b in self.answer(m, p, b) }
            var (st, val) = invokeOnce(m, p, b, run: run)
            if let errMsg = ((val as? [String: Any])?["message"] as? String) ?? failure,
               Runner.isUnauthorizedAutomationError(errMsg) {
                _ = enableAutomation()
                (st, val) = invokeOnce(m, p, b, run: run)
            }
            let payload: [String: Any] = ["value": val, "sessionId": session]; r(st, safeJSONString(payload) ?? "")
        }
        busy = false
    }

    private func captureScreenshotIfRequested(_ m: String, _ path: String) -> UIImage? {
        guard m == "GET" else { return nil }
        var c = (path.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).first ?? "").split(separator: "/").map(String.init)
        if c.first == "session", c.count >= 2 { guard c[1] == session else { return nil }; c.removeFirst(2) }
        guard c.count == 1 && c[0] == "screenshot" else { return nil }
        failure = nil; inCall = true
        let img = XCUIScreen.main.screenshot().image
        inCall = false
        return img
    }

    private static func encodeScreenshot(_ img: UIImage) -> (Int, Any) {
        let target: UIImage
        if img.scale > 1.5 {
            let fmt = UIGraphicsImageRendererFormat(); fmt.scale = 1.0; fmt.opaque = true
            target = UIGraphicsImageRenderer(size: img.size, format: fmt).image { _ in img.draw(in: CGRect(origin: .zero, size: img.size)) }
        } else { target = img }
        guard let data = target.jpegData(compressionQuality: 0.72) ?? target.pngData() ?? img.pngData() else { return Runner.fail(500, "unknown error", "Couldn't encode screenshot") }
        return (200, data.base64EncodedString())
    }

    private func invokeOnce(_ m: String, _ p: String, _ b: String, run: (String, String, String) -> (Int, Any)) -> (Int, Any) {
        failure = nil; inCall = true
        var (st, val) = run(m, p, b); inCall = false
        if let f = failure, st < 400 { (st, val) = Runner.fail(500, "unknown error", f) }
        return (st, val)
    }

    private static func fail(_ st: Int, _ err: String, _ msg: String) -> (Int, Any) { (st, ["error": err, "message": msg, "traceback": ""]) }

    private func answer(_ m: String, _ path: String, _ body: String) -> (Int, Any) {
        var c = (path.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).first ?? "").split(separator: "/").map(String.init)
        let b = (try? JSONSerialization.jsonObject(with: Data(body.utf8))) as? [String: Any] ?? [:]
        if c.first == "session", c.count >= 2 {
            guard c[1] == session else { return Runner.fail(404, "invalid session id", "Session does not exist") }
            if c.count == 2 { if m == "DELETE" { session = UUID().uuidString; found = [:] }; return (200, NSNull()) }
            c.removeFirst(2)
        }
        let scr = UIScreen.main.bounds
        switch (m, c.joined(separator: "/")) {
        case ("GET", "status"): return (200, ["ready": true, "message": "Hive Phone is ready", "state": "success", "os": ["name": "iOS", "version": UIDevice.current.systemVersion]])
        case ("POST", "session"): session = UUID().uuidString; found = [:]; return (200, ["sessionId": session, "capabilities": ["device": "iphone"]])
        case ("GET", "screenshot"): return Runner.encodeScreenshot(XCUIScreen.main.screenshot().image)
        case ("GET", "window/size"): return (200, ["width": Int(scr.width), "height": Int(scr.height)])
        case ("GET", "source"):
            let qbid = URLComponents(string: "http://x/\(path)")?.queryItems?.first(where: { $0.name == "bundleId" })?.value?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !qbid.isEmpty { remember(qbid) }
            let app = qbid.isEmpty ? target().1 : XCUIApplication(bundleIdentifier: qbid)
            do { return (200, Tree.xml(try tree(app, scr), scr)) } catch { return Runner.fail(500, "unknown error", "\(error)") }
        case ("POST", "elements"): return search(b, scr)
        case ("POST", _) where c.count == 3 && c[0] == "element" && c[2] == "value": return type(into: c[1], Runner.text(b))
        case ("POST", "actions"): return touch(b)
        case ("POST", "wda/pressButton"):
            switch b["name"] as? String {
            case "home": XCUIDevice.shared.press(.home)
            #if !targetEnvironment(simulator)
            case "volumeUp": XCUIDevice.shared.press(.volumeUp)
            case "volumeDown": XCUIDevice.shared.press(.volumeDown)
            #endif
            default: return Runner.fail(400, "invalid argument", "Hive Phone can't press \(b["name"] ?? "that")")
            }
            return (200, NSNull())
        case ("POST", "wda/homescreen"): stale = Set(candidates.filter { XCUIApplication(bundleIdentifier: $0).state == .runningForeground }); XCUIDevice.shared.press(.home); return (200, NSNull())
        case ("POST", "wda/keys"):
            let txt = Runner.text(b), bid = (b["bundleId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !bid.isEmpty { remember(bid) }
            let (tid, app) = bid.isEmpty ? target() : (bid, XCUIApplication(bundleIdentifier: bid))
            app.typeText(txt)
            if let firstErr = failure, !Runner.isUnauthorizedAutomationError(firstErr), bid.isEmpty && tid == Runner.springboard {
                for rid in recent where XCUIApplication(bundleIdentifier: rid).state == .runningForeground { failure = nil; XCUIApplication(bundleIdentifier: rid).typeText(txt); if failure == nil { return (200, NSNull()) } }
                failure = nil
                return Runner.fail(400, "focus error", "Foreground app is unknown to Hive Phone (\(firstErr)). Pass bundle_id to phone_input(action='type') or call phone_open_app first.")
            }
            return (200, NSNull())
        case ("POST", "wda/apps/activate"):
            guard let id = b["bundleId"] as? String, !id.isEmpty else { return Runner.fail(400, "invalid argument", "no bundleId") }
            XCUIApplication(bundleIdentifier: id).activate(); stale.remove(id); if failure == nil { remember(id) }; return (200, NSNull())
        case ("GET", "wda/locked"): return (200, Runner.locked())
        case ("GET", "wda/activeAppInfo"): return (200, ["bundleId": front(), "name": "", "pid": 0, "processArguments": [String: Any]()])
        case ("GET", "wda/device/info"):
            let d = UIDevice.current
            #if targetEnvironment(simulator)
            let sim = true
            #else
            let sim = false
            #endif
            return (200, ["uuid": d.identifierForVendor?.uuidString ?? "", "name": d.name, "model": d.model, "os": d.systemVersion, "locale": Locale.current.identifier, "timeZone": TimeZone.current.identifier, "isSimulator": sim])
        default: return Runner.fail(404, "unknown command", "Hive Phone has no \(m) \(path)")
        }
    }

    private var own: String { Bundle.main.bundleIdentifier ?? "" }
    private var candidates: [String] { [own] + recent + Runner.system }
    private var recent: [String] { UserDefaults.standard.stringArray(forKey: "recentApps") ?? [] }
    private func remember(_ id: String) { UserDefaults.standard.set(Array(([id] + recent.filter { $0 != id }).prefix(20)), forKey: "recentApps") }
    private func front() -> String {
        if Runner.locked() { return Runner.springboard }
        for id in candidates {
            let up = XCUIApplication(bundleIdentifier: id).state == .runningForeground
            if !up { stale.remove(id); continue }
            if !stale.contains(id) { return id }
        }
        return Runner.springboard
    }
    private func target() -> (String, XCUIApplication) { let id = front() == own ? Runner.springboard : front(); return (id, XCUIApplication(bundleIdentifier: id)) }
    static func locked() -> Bool {
        var tok: Int32 = 0, st: UInt64 = 0
        if notify_register_check("com.apple.springboard.lockstate", &tok) == 0 { defer { notify_cancel(tok) }; if notify_get_state(tok, &st) == 0, st != 0 { return true } }
        return !UIApplication.shared.isProtectedDataAvailable
    }

    private func tree(_ app: XCUIApplication, _ scr: CGRect) throws -> Node {
        func clip(_ s: String) -> String { s.count > 512 ? String(s.prefix(512)) : s }
        func walk(_ s: XCUIElementSnapshot, _ depth: Int, _ budget: inout Int) -> Node? {
            guard budget > 0 else { return nil }
            let raw = s.elementType.rawValue, f = s.frame, kids = depth < 28 ? s.children : []
            if kids.isEmpty && !Tree.visibleFrame(f, scr)
                && raw != XCUIElement.ElementType.textField.rawValue
                && raw != XCUIElement.ElementType.secureTextField.rawValue
                && raw != XCUIElement.ElementType.searchField.rawValue {
                return nil
            }
            budget -= 1
            let val = s.value.map { clip("\($0)") } ?? ""
            var out: [Node] = []
            if raw == XCUIElement.ElementType.webView.rawValue {
                let limit = min(budget, 600); var sub = limit
                for c in kids where sub > 0 { if let child = walk(c, depth + 1, &sub) { out.append(child) } }
                budget -= limit - sub
            } else {
                for c in kids where budget > 0 { if let child = walk(c, depth + 1, &budget) { out.append(child) } }
            }
            return Node(type: raw, name: clip(s.identifier), label: clip(s.label), value: val, enabled: s.isEnabled, frame: f, children: out)
        }
        let root = try app.snapshot()
        var budget = 1500
        return walk(root, 0, &budget) ?? Node(type: root.elementType.rawValue, name: clip(root.identifier), label: clip(root.label), value: "", enabled: root.isEnabled, frame: root.frame, children: [])
    }
    private func search(_ b: [String: Any], _ scr: CGRect) -> (Int, Any) {
        let v = b["value"] as? String ?? ""
        let fmt: String
        switch b["using"] as? String {
        case "predicate string": fmt = v
        case "accessibility id", "id", "name": fmt = NSPredicate(format: "name == %@", v).predicateFormat
        case "class name": fmt = NSPredicate(format: "type == %@", v).predicateFormat
        default: return Runner.fail(400, "invalid selector", "Hive Phone searches by predicate string, accessibility id or class name")
        }
        let (id, app) = target(), root: Node
        do { root = try tree(app, scr) } catch { return Runner.fail(500, "unknown error", "\(error)") }
        let (nodes, why) = Tree.find(root, fmt, scr)
        guard let nodes else { return Runner.fail(400, "invalid selector", why ?? "bad predicate") }
        if found.count > 1000 { found = [:] }
        return (200, nodes.map { n in let e = UUID().uuidString; found[e] = Found(bundle: id, type: n.type, name: n.name, frame: n.frame); return ["ELEMENT": e, "element-6066-11e4-a52e-4f735466cecf": e] })
    }
    private func type(into id: String, _ text: String) -> (Int, Any) {
        let stale = Runner.fail(404, "stale element reference", "The element is no longer on the screen")
        guard let f = found[id], let kind = XCUIElement.ElementType(rawValue: f.type) else { return stale }
        var q = XCUIApplication(bundleIdentifier: f.bundle).descendants(matching: kind)
        if !f.name.isEmpty { q = q.matching(identifier: f.name) }
        guard let e = q.allElementsBoundByIndex.prefix(40).first(where: { abs($0.frame.minX - f.frame.minX) < 1 && abs($0.frame.minY - f.frame.minY) < 1 && abs($0.frame.width - f.frame.width) < 1 }) else { return stale }
        e.typeText(text)
        if let why = failure, why.lowercased().contains("focus") { failure = nil; e.tap(); e.typeText(text) }
        return (200, NSNull())
    }
    private static func text(_ b: [String: Any]) -> String { (b["value"] as? [Any])?.map { "\($0)" }.joined() ?? b["text"] as? String ?? "" }
    private func touch(_ b: [String: Any]) -> (Int, Any) {
        guard let steps = (b["actions"] as? [[String: Any]])?.first?["actions"] as? [[String: Any]] else { return Runner.fail(400, "invalid argument", "no pointer actions") }
        let origin = target().1.coordinate(withNormalizedOffset: .zero)
        let at = { (p: CGPoint) in origin.withOffset(CGVector(dx: p.x, dy: p.y)) }
        var start: CGPoint?, end: CGPoint?, down = false, hold = 0.0, glide = 0.0
        for a in steps {
            let x = (a["x"] as? NSNumber)?.doubleValue, y = (a["y"] as? NSNumber)?.doubleValue, secs = ((a["duration"] as? NSNumber)?.doubleValue ?? 0) / 1000
            switch a["type"] as? String {
            case "pointerMove": guard let x, let y else { continue }; if down { end = CGPoint(x: x, y: y); glide += secs } else { start = CGPoint(x: x, y: y) }
            case "pointerDown": down = true
            case "pause": if down && end == nil { hold += secs }
            case "pointerUp":
                guard down, let s = start else { continue }
                if let e = end { at(s).press(forDuration: max(hold, 0.05), thenDragTo: at(e), withVelocity: XCUIGestureVelocity(rawValue: max(hypot(e.x - s.x, e.y - s.y) / max(glide, 0.05), 100)), thenHoldForDuration: 0) }
                else if hold >= 0.5 { at(s).press(forDuration: hold) } else { at(s).tap() }
                (down, start, end, hold, glide) = (false, end ?? s, nil, 0, 0)
            default: break
            }
        }
        return (200, NSNull())
    }
}

struct Node { var type: UInt; var name, label, value: String; var enabled: Bool; var frame: CGRect; var children: [Node] }

enum Tree {
    static let types = ["Any","Other","Application","Group","Window","Sheet","Drawer","Alert","Dialog","Button","RadioButton","RadioGroup","CheckBox","DisclosureTriangle","PopUpButton","ComboBox","MenuButton","ToolbarButton","Popover","Keyboard","Key","NavigationBar","TabBar","TabGroup","Toolbar","StatusBar","Table","TableRow","TableColumn","Outline","OutlineRow","Browser","CollectionView","Slider","PageIndicator","ProgressIndicator","ActivityIndicator","SegmentedControl","Picker","PickerWheel","Switch","Toggle","Link","Image","Icon","SearchField","ScrollView","ScrollBar","StaticText","TextField","SecureTextField","DatePicker","TextView","Menu","MenuItem","MenuBar","MenuBarItem","Map","WebView","IncrementArrow","DecrementArrow","Timeline","RatingIndicator","ValueIndicator","SplitGroup","Splitter","RelevanceIndicator","ColorWell","HelpTag","Matte","DockItem","Ruler","RulerMarker","Grid","LevelIndicator","Cell","LayoutArea","LayoutItem","Handle","Stepper","Tab","TouchBar","StatusItem"]
    static func typeName(_ r: UInt) -> String { "XCUIElementType" + (r < types.count ? types[Int(r)] : "Other") }
    static func visibleFrame(_ f: CGRect, _ scr: CGRect) -> Bool { f.width > 0 && f.height > 0 && f.intersects(scr) }
    static func visible(_ n: Node, _ scr: CGRect) -> Bool { visibleFrame(n.frame, scr) }
    static func attributes(_ n: Node, _ scr: CGRect) -> [String: Any] {
        let f = n.frame; return ["type": typeName(n.type), "name": n.name, "label": n.label, "value": n.value, "enabled": n.enabled, "visible": visible(n, scr), "x": num(f.minX), "y": num(f.minY), "width": num(f.width), "height": num(f.height)]
    }
    static func flat(_ n: Node) -> [Node] { [n] + n.children.flatMap(flat) }
    static func find(_ root: Node, _ fmt: String, _ scr: CGRect) -> ([Node]?, String?) {
        var err: NSString?, out: [Node]?
        _ = HiveTry({ let p = NSPredicate(format: fmt); out = flat(root).filter { p.evaluate(with: attributes($0, scr)) }; return nil }, &err)
        return (err == nil ? out : nil, err as String?)
    }
    static func xml(_ root: Node, _ scr: CGRect) -> String {
        var out = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<AppiumAUT>"
        func add(_ n: Node, _ idx: Int) {
            let tag = typeName(n.type), f = n.frame
            out += "<\(tag)"
            for (k, v) in [("type", tag), ("name", n.name), ("label", n.label), ("value", n.value), ("enabled", "\(n.enabled)"), ("visible", "\(visible(n, scr))"), ("x", "\(num(f.minX))"), ("y", "\(num(f.minY))"), ("width", "\(num(f.width))"), ("height", "\(num(f.height))"), ("index", "\(idx)")] { out += " \(k)=\"\(esc(v))\"" }
            if n.children.isEmpty { out += "/>"; return }
            out += ">"; for (i, c) in n.children.enumerated() { add(c, i) }; out += "</\(tag)>"
        }
        add(root, 0); return out + "</AppiumAUT>"
    }
    static func esc(_ s: String) -> String { s.reduce(into: "") { o, c in switch c { case "&": o += "&amp;"; case "<": o += "&lt;"; case ">": o += "&gt;"; case "\"": o += "&quot;"; case "\n": o += "&#10;"; default: o.append(c) } } }
    private static func num(_ x: CGFloat) -> Int { x.isFinite ? Int(x.rounded()) : 0 }
}

enum Probe {
    private static var count = 0, failures: [[String: Any]] = []
    static func state() -> [String: Any] {
        let app = UIApplication.shared
        let appSt = [UIApplication.State.active: "active", .inactive: "inactive", .background: "background"][app.applicationState] ?? "?"
        let names: [UIScene.ActivationState: String] = [.unattached: "unattached", .foregroundActive: "foregroundActive", .foregroundInactive: "foregroundInactive", .background: "background"]
        let scenes = app.connectedScenes.map { s -> [String: Any] in let ws = s as? UIWindowScene; return ["class": String(describing: type(of: s)), "state": names[s.activationState] ?? "?", "role": s.session.role.rawValue, "windows": ws?.windows.count ?? 0, "keyWindow": ws?.keyWindow.map { w in w.rootViewController.map { String(describing: type(of: $0)) } ?? "no controller" } ?? "none"] }
        var win: Any = "none"
        if let w = Dashboard.window {
            win = ["inScene": w.windowScene != nil, "sceneState": w.windowScene.map { names[$0.activationState] ?? "?" } ?? "none", "hidden": w.isHidden, "key": w.isKeyWindow,
                   "frame": NSCoder.string(for: w.frame), "reload": NSCoder.string(for: Dashboard.reloadFrame), "web": NSCoder.string(for: Dashboard.webFrame), "page": Dashboard.page]
        }
        return ["app": appSt, "delegate": app.delegate.map { String(describing: type(of: $0)) } ?? "none", "scenes": scenes, "window": win, "taps": Dashboard.taps,
                "sceneManifest": Bundle.main.object(forInfoDictionaryKey: "UIApplicationSceneManifest") != nil, "calls": failures]
    }
    @discardableResult static func log(_ step: String, _ run: String) -> String {
        count += 1; var s = state(); s["step"] = step; s["n"] = count
        let line = (JSONSerialization.isValidJSONObject(s) ? (try? JSONSerialization.data(withJSONObject: s, options: [.sortedKeys])) : nil).map { String(decoding: $0, as: UTF8.self) } ?? step
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0], f = docs.appendingPathComponent("probe-\(run).log")
        if let h = try? FileHandle(forWritingTo: f) { h.seekToEndOfFile(); h.write(Data((line + "\n").utf8)); try? h.close() } else { try? Data((line + "\n").utf8).write(to: f) }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: docs.appendingPathComponent(String(format: "probe-%@-%02d.png", run, count)))
        return line
    }
    @discardableResult static func call(_ m: String, _ p: String, _ b: [String: Any]? = nil) -> Int {
        var st = 0, resp = ""
        let body = b.flatMap { try? JSONSerialization.data(withJSONObject: $0) }.map { String(decoding: $0, as: UTF8.self) } ?? ""
        let sem = DispatchSemaphore(value: 0)
        Runner.shared.handle(m, p, body) { st = $0; resp = $1; sem.signal() }
        _ = sem.wait(timeout: .now() + 15)
        if st != 200 { failures.append(["method": m, "path": p, "status": st, "error": String(resp.prefix(512))]) }
        return st
    }
    static func tapReload() {
        let r = Dashboard.reloadFrame; guard !r.isEmpty else { return }
        call("POST", "/actions".withSession, ["actions": [["type": "pointer", "id": "finger", "parameters": ["pointerType": "touch"], "actions": [
            ["type": "pointerMove", "duration": 0, "x": r.midX, "y": r.midY], ["type": "pointerDown", "button": 0], ["type": "pause", "duration": 60], ["type": "pointerUp", "button": 0]]]]])
    }
    static func icon() {
        let run = "icon", own = Bundle.main.bundleIdentifier ?? ""
        for n in [UIApplication.didBecomeActiveNotification, UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification, UIApplication.willEnterForegroundNotification, UIScene.willConnectNotification, UIScene.didActivateNotification, UIScene.didEnterBackgroundNotification] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { _ in log("event: \(n.rawValue)", run) }
        }
        let steps: [(TimeInterval, () -> Void)] = [
            (1, { Dashboard.preview() }), (3, { log("launched from the icon", run) }), (4, { tapReload() }), (6, { log("after a tap on Reload", run) }),
            (8, { call("POST", "/wda/apps/activate".withSession, ["bundleId": "com.apple.Preferences"]) }), (11, { log("Settings in front (an agent's action)", run) }),
            (13, { XCUIApplication(bundleIdentifier: own).activate() }), (16, { log("back in front via XCUIApplication.activate()", run) }), (17, { tapReload() }),
            (19, { log("after a tap on Reload", run) }), (21, { call("POST", "/wda/homescreen", [:]) }), (24, { log("home screen (an agent's action)", run) }),
            (66, { log("home screen after forty-five seconds", run) }), (74, { log("after the host launched it from its icon again", run) }),
            (75, { tapReload() }), (77, { log("after a tap on Reload", run) }), (78, { log("done", run) }),
        ]
        func next(_ i: Int) {
            guard i < steps.count else { return }
            Timer.scheduledTimer(withTimeInterval: max(steps[i].0 - (i == 0 ? 0 : steps[i - 1].0), 0.01), repeats: false) { _ in steps[i].1(); next(i + 1) }
        }
        next(0)
    }
}

private extension String {
    var withSession: String {
        var sid = ""
        Runner.shared.handle("GET", "/status", "") { _, b in sid = ((try? JSONSerialization.jsonObject(with: Data(b.utf8))) as? [String: Any])?["sessionId"] as? String ?? "" }
        return "/session/\(sid)\(self)"
    }
}
