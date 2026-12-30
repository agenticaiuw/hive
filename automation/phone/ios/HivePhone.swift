// HivePhone XCTest runner: XCUITest automation driver entry point and smoke verification.
import CoreGraphics
import Foundation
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
            let body = b.flatMap { safeJSONString($0) } ?? ""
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
