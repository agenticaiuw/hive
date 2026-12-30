import CoreGraphics
import Foundation
import notify
import UIKit
import XCTest
@testable import HiveApp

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
