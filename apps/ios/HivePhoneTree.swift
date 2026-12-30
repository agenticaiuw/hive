import CoreGraphics
import Foundation
import UIKit
import XCTest
@testable import HiveApp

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
        let line = safeJSONString(s, options: [.sortedKeys]) ?? step
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0], f = docs.appendingPathComponent("probe-\(run).log")
        if let h = try? FileHandle(forWritingTo: f) { h.seekToEndOfFile(); h.write(Data((line + "\n").utf8)); try? h.close() } else { try? Data((line + "\n").utf8).write(to: f) }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: docs.appendingPathComponent(String(format: "probe-%@-%02d.png", run, count)))
        return line
    }
    @discardableResult static func call(_ m: String, _ p: String, _ b: [String: Any]? = nil) -> Int {
        var st = 0, resp = ""
        let body = b.flatMap { safeJSONString($0) } ?? ""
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
