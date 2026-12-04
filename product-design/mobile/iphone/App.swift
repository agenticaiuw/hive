// HiveApp framework: Dashboard UI, WebSocket Link, Tailnet Pairing, and embedded libtailscale node.
import CoreText
import Foundation
import Network
import Tailscale
import UIKit
import WebKit

@objc(HiveDashboard) public final class Dashboard: UIViewController, WKNavigationDelegate {
    private(set) static var window: UIWindow?
    static var taps = 0

    @objc public static func show() {
        attach()
        for n in [UIScene.willConnectNotification, UIScene.willEnterForegroundNotification, UIScene.didActivateNotification, UIApplication.didBecomeActiveNotification] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { _ in attach() }
        }
    }

    static var scene: UIWindowScene? {
        let ss = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return ss.first { $0.activationState == .foregroundActive } ?? ss.first { $0.activationState == .foregroundInactive } ?? ss.first
    }

    private static func attach() {
        let s = scene
        let w = window ?? {
            let w = s.map { UIWindow(windowScene: $0) } ?? UIWindow(frame: UIScreen.main.bounds)
            w.rootViewController = Dashboard(); w.windowLevel = .normal + 1; w.overrideUserInterfaceStyle = .dark; return w
        }()
        if let s, w.windowScene !== s { w.windowScene = s }
        w.isHidden = false; w.makeKeyAndVisible(); window = w
    }

    private static var dashboard: Dashboard? { (window?.rootViewController as? Dashboard).flatMap { $0.isViewLoaded ? $0 : nil } }
    static var reloadFrame: CGRect { dashboard.map { $0.reload.convert($0.reload.bounds, to: nil) } ?? .zero }
    static var webFrame: CGRect { dashboard.map { $0.web.convert($0.web.bounds, to: nil) } ?? .zero }
    static var page: String { dashboard?.page ?? "no window" }

    static func preview() {
        guard let d = dashboard, Link.shared.pairing == nil else { return }
        d.page = "loading the probe's page"
        d.web.loadHTMLString("<meta name=viewport content='width=device-width'><style>:root{color-scheme:dark;font-family:system-ui;color:#f6f1e6}</style><h1>Hive</h1><p>The probe's page, in Hive's web view.</p>", baseURL: nil)
    }

    private let status = UILabel(), control = UILabel(), card = UIView(), actions = UIStackView()
    private let signIn = UIButton(type: .system), reload = UIButton(type: .system), install = UIButton(type: .system)
    private let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
    private var shown: URL?, page = "nothing yet"

    // Hive's look, as in the dashboard: warm ink, cream text, honey for the one main action, Inter throughout. Dark only.
    private static func ink(_ hex: UInt32) -> UIColor { UIColor(red: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255, blue: CGFloat(hex & 255) / 255, alpha: 1) }
    private static let bg = ink(0x14110F), surface = ink(0x1C1916), line = ink(0x2D2924), strong = ink(0x48413A), text = ink(0xF6F1E6), muted = ink(0xB5ADA2), faint = ink(0x8A8277)
    private static let honey = ink(0xF0B43A), onHoney = ink(0x1D1404), alert = ink(0xF08A6C)
    private static let inter: Bool = {
        let files = FileManager.default.enumerator(at: Bundle.main.bundleURL, includingPropertiesForKeys: nil)
        while let f = files?.nextObject() as? URL { if f.lastPathComponent == "inter.woff2" { CTFontManagerRegisterFontsForURL(f as CFURL, .process, nil); break } }
        return !UIFont.fontNames(forFamilyName: "Inter").isEmpty
    }()
    private static func font(_ size: CGFloat, _ weight: UIFont.Weight = .regular) -> UIFont {
        guard inter else { return .systemFont(ofSize: size, weight: weight) }
        return UIFont(descriptor: UIFontDescriptor(fontAttributes: [.family: "Inter", .traits: [UIFontDescriptor.TraitKey.weight: weight]]), size: size)
    }
    private static func pill(_ b: UIButton, _ title: String, primary: Bool) {
        var c = primary ? UIButton.Configuration.filled() : UIButton.Configuration.bordered()
        c.title = title; c.cornerStyle = .capsule; c.contentInsets = NSDirectionalEdgeInsets(top: 9, leading: 16, bottom: 9, trailing: 16)
        c.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { var a = $0; a.font = font(15, .semibold); return a }
        c.baseBackgroundColor = primary ? honey : surface; c.baseForegroundColor = primary ? onHoney : text
        if !primary { c.background.strokeColor = strong; c.background.strokeWidth = 1 }
        b.configuration = c
    }

    public override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    // The dashboard fills the screen. Above it sits one quiet line: which Hive this is (or what is in the way) and Reload.
    public override func viewDidLoad() {
        super.viewDidLoad()
        overrideUserInterfaceStyle = .dark; view.backgroundColor = Dashboard.bg
        status.numberOfLines = 0; status.font = Dashboard.font(13)
        Dashboard.pill(signIn, "Sign in with Tailscale", primary: true)
        signIn.addAction(UIAction { _ in if let u = Tailnet.shared.loginURL { UIApplication.shared.open(u) } }, for: .touchUpInside)
        var r = UIButton.Configuration.plain()
        r.image = UIImage(systemName: "arrow.clockwise", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        r.baseForegroundColor = Dashboard.muted; r.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 12, bottom: 10, trailing: 0)
        reload.configuration = r; reload.accessibilityLabel = "Reload"
        reload.addAction(UIAction { [weak self] _ in Dashboard.taps += 1; guard let self else { return }; self.shown = nil; Link.shared.retryNow(); self.refresh() }, for: .touchUpInside)
        Dashboard.pill(install, "Update Hive", primary: false)
        install.addAction(UIAction { [weak self] _ in self?.updateHive() }, for: .touchUpInside)
        for b in [install, signIn, reload] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let top = UIStackView(arrangedSubviews: [status, reload]); top.alignment = .center; top.spacing = 8
        for v in [signIn, install, UIView()] { actions.addArrangedSubview(v) }; actions.spacing = 8
        control.numberOfLines = 0; control.font = Dashboard.font(14); control.textColor = Dashboard.text; control.translatesAutoresizingMaskIntoConstraints = false
        card.backgroundColor = Dashboard.surface; card.layer.cornerRadius = 16; card.layer.borderWidth = 1; card.layer.borderColor = Dashboard.line.cgColor; card.addSubview(control)
        NSLayoutConstraint.activate([control.topAnchor.constraint(equalTo: card.topAnchor, constant: 12), control.bottomAnchor.constraint(equalTo: card.bottomAnchor, constant: -12),
            control.leadingAnchor.constraint(equalTo: card.leadingAnchor, constant: 14), control.trailingAnchor.constraint(equalTo: card.trailingAnchor, constant: -14)])
        let bar = UIStackView(arrangedSubviews: [top, actions, card]); bar.axis = .vertical; bar.spacing = 8
        web.navigationDelegate = self; web.isOpaque = false; web.backgroundColor = .clear; web.scrollView.backgroundColor = .clear
        for v in [bar, web] { v.translatesAutoresizingMaskIntoConstraints = false; view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([bar.topAnchor.constraint(equalTo: g.topAnchor), bar.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 16),
            bar.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16), web.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 4),
            web.leadingAnchor.constraint(equalTo: view.leadingAnchor), web.trailingAnchor.constraint(equalTo: view.trailingAnchor), web.bottomAnchor.constraint(equalTo: g.bottomAnchor)])
        NotificationCenter.default.addObserver(forName: Tailnet.changed, object: nil, queue: .main) { [weak self] _ in self?.refresh() }
        refresh()
    }

    private func updateHive() {
        guard let url = Link.shared.update else { showNotice("Hive is up to date", "No newer published build is available."); return }
        install.isEnabled = false; install.configuration?.showsActivityIndicator = true
        UIApplication.shared.open(url, options: [:]) { [weak self] ok in
            guard let self else { return }
            self.install.isEnabled = true; self.install.configuration?.showsActivityIndicator = false
            self.showNotice(ok ? "Hive update" : "Couldn't open the installer", ok ? "Confirm Install in the iOS prompt, then reopen Hive when the download finishes." : "iOS couldn't open the Hive install link.")
        }
    }

    private func showNotice(_ title: String, _ message: String) {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: title, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default)); present(a, animated: true)
    }

    private func refresh() {
        let link = Link.shared
        status.text = link.connected ? link.pairing?.host : link.summary; status.textColor = link.connected ? Dashboard.faint : Dashboard.muted
        signIn.isHidden = Tailnet.shared.loginURL == nil || Tailnet.shared.running
        install.isHidden = link.update == nil; actions.isHidden = signIn.isHidden && install.isHidden
        control.text = link.control; card.isHidden = link.calls != nil || link.control.isEmpty
        guard let p = Link.shared.pairing, Tailnet.shared.running, shown != p.dashboard else { return }
        web.configuration.websiteDataStore.proxyConfigurations = Tailnet.shared.proxy.map { [$0] } ?? []
        shown = p.dashboard; page = "loading \(p.host)"; reload.configuration?.showsActivityIndicator = true
        web.load(URLRequest(url: p.dashboard, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30))
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { reload.configuration?.showsActivityIndicator = false; page = "loaded \(webView.url?.host ?? "the probe's page")" }
    public func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url, url.scheme == "itms-services" else { decisionHandler(.allow); return }
        decisionHandler(.cancel)
        UIApplication.shared.open(url, options: [:]) { [weak self] ok in if !ok { self?.showNotice("Couldn't open the installer", "iOS couldn't open the Hive install link.") } }
    }
    public func webView(_ w: WKWebView, didFail n: WKNavigation!, withError e: Error) { failed(e) }
    public func webView(_ w: WKWebView, didFailProvisionalNavigation n: WKNavigation!, withError e: Error) { failed(e) }
    private func failed(_ e: Error) {
        if (e as NSError).code == NSURLErrorCancelled { return }
        shown = nil; page = "failed: \(e.localizedDescription)"; reload.configuration?.showsActivityIndicator = false
        status.text = "Couldn’t load Hive: \(e.localizedDescription)"; status.textColor = Dashboard.alert
    }
}

@objc(HiveLink) public final class Link: NSObject, URLSessionWebSocketDelegate {
    @objc public static let shared = Link()
    static let protocolVersion = 1
    var calls: ((String, String, String, @escaping (Int, String) -> Void) -> Void)? { didSet { changed() } }
    @objc public var control = "" { didSet { changed() } }
    private(set) var pairing: Pairing?, connected = false, refused = false, update: URL?
    private var session: URLSession?, socket: URLSessionWebSocketTask?, failing = false, retry = 0
    private let auto = TailnetPairing()
    static var version: String { (Bundle.main.object(forInfoDictionaryKey: "HiveVersion") as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "dev" }

    @objc public func start() {
        pairing = Pairing.load()
        NotificationCenter.default.addObserver(forName: Tailnet.changed, object: nil, queue: .main) { [weak self] _ in
            if let self, self.socket == nil, !self.failing, self.pairing != nil, Tailnet.shared.running { self.connect() }
        }
        connect()
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.lookForPairing() }
        Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            guard let ws = self?.socket else { return }
            ws.sendPing { err in DispatchQueue.main.async { guard let self else { return }; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
        }
    }

    func retryNow() {
        Tailnet.shared.start(); Tailnet.shared.pollNow()
        if pairing == nil || failing { lookForPairing(force: true) } else if socket == nil { connect() }
    }

    private func lookForPairing(force: Bool = false) {
        if let saved = Pairing.load(), saved != pairing { adopt(saved); return }
        guard pairing == nil || failing else { return }
        if pairing == nil { Tailnet.shared.start() }
        let prev = pairing
        auto.look(savedHost: prev?.host, force: force) { [weak self] found in
            guard let self, self.pairing == prev, Pairing.load() == prev, (prev == nil || self.failing), found != prev else { return }
            found.save(); self.adopt(found)
        }
    }

    private func adopt(_ found: Pairing) {
        pairing = found; update = nil; refused = false; failing = false; retry = 0; connected = false
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); session?.invalidateAndCancel(); session = nil
        changed(); connect()
    }

    private func connect() {
        guard socket == nil, let p = pairing else { return }
        if !Tailnet.shared.running { Tailnet.shared.start(); return }
        if session == nil {
            let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 25; cfg.timeoutIntervalForResource = 30
            if let proxy = Tailnet.shared.proxy { cfg.proxyConfigurations = [proxy] }
            session = URLSession(configuration: cfg, delegate: self, delegateQueue: .main)
        }
        var r = URLRequest(url: p.url)
        r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("phone:iphone", forHTTPHeaderField: "X-Hive-Node")
        r.setValue(Link.version, forHTTPHeaderField: "X-Hive-Version"); r.setValue(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String, forHTTPHeaderField: "X-Hive-Build")
        r.setValue("\(Link.protocolVersion)", forHTTPHeaderField: "X-Hive-Protocol")
        let ws = session!.webSocketTask(with: r); ws.maximumMessageSize = 2 << 20; socket = ws; ws.resume(); receive(ws)
    }

    public func urlSession(_ s: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol p: String?) {
        guard webSocketTask == socket else { return }
        connected = true; failing = false; retry = 0; refused = false; changed(); sendDeveloperIdentity()
    }

    @objc public func saveDeveloperIdentity(_ device: String) { UserDefaults.standard.set(device, forKey: "HiveIdentityToSend"); sendDeveloperIdentity() }

    private func sendDeveloperIdentity() {
        guard connected, let dev = UserDefaults.standard.string(forKey: "HiveIdentityToSend"), let p = pairing, let session,
              let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first,
              let id = try? Data(contentsOf: docs.appendingPathComponent("developer-pairing.plist")) else { return }
        var r = URLRequest(url: p.dashboard.appendingPathComponent("phone/bootstrap/\(dev)"))
        r.httpMethod = "POST"; r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("application/x-plist", forHTTPHeaderField: "Content-Type"); r.httpBody = id
        session.dataTask(with: r) { _, res, _ in if let c = (res as? HTTPURLResponse)?.statusCode, c == 200 || c == 409 { UserDefaults.standard.removeObject(forKey: "HiveIdentityToSend") } }.resume()
    }

    private func changed() { NotificationCenter.default.post(name: Tailnet.changed, object: nil) }

    var summary: String {
        let t = Tailnet.shared
        guard let p = pairing else { return !t.running ? "Use the same Tailscale account as your Hive Server." : (auto.note.isEmpty ? "Looking for your Hive Server…" : auto.note) }
        if !t.running { return t.loginURL != nil ? "Sign in with Tailscale to reach your Hive Server." : t.state.hasPrefix("Tailscale didn't") ? t.state : "Starting Tailscale…" }
        if refused { return "\(p.host) turned this phone down. Hive is asking again." }
        return connected ? "Connected to \(p.host)." : "Connecting to \(p.host)…"
    }

    private func reconnect(_ ws: URLSessionWebSocketTask) {
        guard ws == socket else { return }
        socket = nil; failing = true; connected = false
        let st = (ws.response as? HTTPURLResponse)?.statusCode ?? 0
        if st == 401 || st == 403 { refused = true }
        ws.cancel(with: .goingAway, reason: nil); changed()
        let delay = refused ? 60 : min(30, 1 << min(retry, 5)); retry += 1
        DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(delay)) { if self.socket == nil { self.connect() } }
    }

    private func receive(_ ws: URLSessionWebSocketTask) {
        ws.receive { [weak self] res in
            DispatchQueue.main.async {
                guard let self, ws == self.socket else { return }
                switch res {
                case .failure: self.reconnect(ws)
                case .success(let msg):
                    self.refused = false; self.failing = false
                    let data: Data? = switch msg { case .string(let s): s.data(using: .utf8); case .data(let d): d; @unknown default: nil }
                    if let data, let cmd = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
                        if cmd.keys.contains("update") {
                            self.update = (cmd["update"] as? String).flatMap(URL.init(string:)).flatMap { $0.scheme == "itms-services" ? $0 : nil }
                            self.changed()
                        } else { self.forward(cmd, ws) }
                    }
                    self.receive(ws)
                }
            }
        }
    }

    private static let routes = try! NSRegularExpression(pattern: "^/(status|screenshot|session|wda)(/|\\?|$)")

    private func forward(_ cmd: [String: Any], _ ws: URLSessionWebSocketTask) {
        guard let path = cmd["path"] as? String, let method = cmd["method"] as? String, let id = cmd["id"] as? String, let body = cmd["body"] as? String,
              Link.routes.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)) != nil,
              !path.contains(".."), !path.contains("%"), !path.contains("\\"), ["GET", "POST", "DELETE"].contains(method) else { return }
        guard let calls else {
            let off = ["value": ["error": "phone control is off", "message": control.isEmpty ? "Phone control is starting." : control]]
            return reply(id, 503, (try? JSONSerialization.data(withJSONObject: off)).map { String(decoding: $0, as: UTF8.self) } ?? "", ws)
        }
        Link.performControl { [weak self] in calls(method, path, body) { [weak self] st, txt in self?.reply(id, st, txt, ws) } }
    }

    static func performControl(_ work: @escaping () -> Void) {
        CFRunLoopPerformBlock(CFRunLoopGetMain(), RunLoop.Mode.common.rawValue as CFString, work)
        CFRunLoopWakeUp(CFRunLoopGetMain())
    }

    private func reply(_ id: String, _ st: Int, _ txt: String, _ ws: URLSessionWebSocketTask) {
        let (s, t) = txt.utf8.count > 12 << 20 ? (502, "{\"error\":\"response too large\"}") : (st, txt)
        guard let j = try? JSONSerialization.data(withJSONObject: ["id": id, "status": s, "body": t]), let str = String(data: j, encoding: .utf8) else { return }
        ws.send(.string(str)) { [weak self] err in if err != nil { DispatchQueue.main.async { self?.reconnect(ws) } } }
    }
}

struct Pairing: Equatable {
    static var saved: URL { URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Documents/phone-relay.json") }
    let url: URL; let token: String
    var host: String { url.host ?? "" }
    var tailnet: Bool {
        let h = host.lowercased(), p = h.split(separator: ".").compactMap { Int($0) }
        return h.hasSuffix(".ts.net") || (p.count == 4 && p[0] == 100 && (64..<128).contains(p[1]))
    }
    var dashboard: URL {
        var c = URLComponents(url: url, resolvingAgainstBaseURL: false)!; c.scheme = "http"; c.path = String(c.path.dropLast("phone/device".count)); c.query = nil; return c.url!
    }
    static func checked(_ json: Any?) -> Pairing? {
        guard let d = json as? [String: Any], let ep = d["url"] as? String, let tok = d["token"] as? String, (40...512).contains(tok.count),
              let u = URL(string: ep), u.scheme == "ws", !(u.host ?? "").isEmpty, u.path.hasSuffix("/device") else { return nil }
        let p = Pairing(url: u, token: tok); return p.tailnet ? p : nil
    }
    static func load() -> Pairing? { (try? Data(contentsOf: saved)).flatMap { checked(try? JSONSerialization.jsonObject(with: $0)) } }
    func save() { try? (try? JSONSerialization.data(withJSONObject: ["url": url.absoluteString, "token": token]))?.write(to: Pairing.saved, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication]) }
}

final class TailnetPairing {
    private var busy = false, last = Date.distantPast
    private(set) var note = ""
    private func setNote(_ n: String) { guard note != n else { return }; note = n; NotificationCenter.default.post(name: Tailnet.changed, object: nil) }

    func look(savedHost: String?, force: Bool = false, _ found: @escaping (Pairing) -> Void) {
        guard !busy, Tailnet.shared.running, let proxy = Tailnet.shared.proxy, force || last.timeIntervalSinceNow < -10 else { return }
        let st = Tailnet.shared.status, targets = Tailnet.hiveTargets(in: st, savedHost: savedHost)
        guard !targets.isEmpty else {
            if let first = Tailnet.offlineHives(in: st).first { setNote("Your Hive Server (\(first)) is offline. Start it, then reload.") }
            else if st["Peer"] != nil { setNote("No Hive Server is on this Tailscale account yet. Start one with the same account, then reload.") }
            return
        }
        busy = true; last = Date()
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 8; cfg.proxyConfigurations = [proxy]
        let session = URLSession(configuration: cfg)
        Task {
            enum Outcome { case paired(Pairing), failed(String) }
            var pairing: Pairing?, failure: String?
            await withTaskGroup(of: Outcome.self) { group in
                for hostList in targets {
                    group.addTask {
                        var err = "no response"
                        for host in hostList {
                            guard let base = URL(string: "http://\(host)") else { continue }
                            do {
                                let (h, _) = try await session.data(from: base.appendingPathComponent("health"))
                                guard (try? JSONSerialization.jsonObject(with: h) as? [String: Any])?["ok"] as? Bool == true else { err = "\(host) is not a Hive Server"; continue }
                            } catch { err = "\(host): \(error.localizedDescription)"; continue }
                            var r = URLRequest(url: base.appendingPathComponent("api/phone/tailnet")); r.httpMethod = "POST"
                            do {
                                let (b, res) = try await session.data(for: r), code = (res as? HTTPURLResponse)?.statusCode ?? 0
                                guard code == 200 else { let m = (try? JSONSerialization.jsonObject(with: b) as? [String: Any])?["error"] as? String; err = "\(host) refused pairing (HTTP \(code)\(m.map { ": \($0)" } ?? ""))"; continue }
                                let cand = Pairing.checked(try? JSONSerialization.jsonObject(with: b))
                                if let savedHost, cand?.host.caseInsensitiveCompare(savedHost) != .orderedSame { err = "\(host) returned a different server address"; continue }
                                if let cand { return .paired(cand) }
                                err = "\(host) returned an invalid pairing"
                            } catch { err = "\(host): \(error.localizedDescription)" }
                        }
                        return .failed(err)
                    }
                }
                for await o in group { switch o { case .paired(let p): if pairing == nil { pairing = p; group.cancelAll() }; case .failed(let e): if failure == nil { failure = e } } }
            }
            session.invalidateAndCancel()
            let (res, det) = (pairing, failure)
            await MainActor.run {
                self.busy = false
                if let res { self.setNote(""); found(res) }
                else if let det { self.setNote("Couldn’t connect to your Hive Server (\(det)). Reload to try again.") }
            }
        }
    }
}

final class Tailnet {
    static let shared = Tailnet()
    static let changed = Notification.Name("hive.changed")
    var hostname = "hive-phone"
    private(set) var state = "", loginURL: URL?, proxy: ProxyConfiguration?, status: [String: Any] = [:]
    private var sd: Int32 = -1, polling = false
    var running: Bool { proxy != nil }

    func start() {
        guard sd < 0 else { return }
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("tailscale")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let s = tailscale_new(); tailscale_set_dir(s, dir.path); tailscale_set_hostname(s, hostname); tailscale_set_logfd(s, -1)
        guard tailscale_start(s) == 0 else { update("Tailscale didn't start: \(Tailnet.error(s))", nil, nil); return }
        sd = s
        DispatchQueue.global().async { _ = tailscale_up(s) }
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.poll() }
        poll()
    }

    func pollNow() { poll() }

    private func poll() {
        guard sd >= 0, !polling else { return }
        polling = true; let (s, needProxy) = (sd, proxy == nil)
        DispatchQueue.global().async {
            var out: UnsafeMutablePointer<CChar>?, st: [String: Any] = [:]
            if tailscale_status_json(s, &out) == 0, let out { st = (try? JSONSerialization.jsonObject(with: Data(bytes: out, count: strlen(out)))) as? [String: Any] ?? [:]; free(out) }
            let state = st["BackendState"] as? String ?? ""
            let login = (st["AuthURL"] as? String).flatMap { $0.isEmpty ? nil : URL(string: $0) }
            let proxy = state == "Running" && needProxy ? Tailnet.loopback(s) : nil
            DispatchQueue.main.async { self.polling = false; self.status = st; self.update(state, state == "Running" ? nil : login, proxy) }
        }
    }

    private func update(_ state: String, _ login: URL?, _ proxy: ProxyConfiguration?) {
        let before = (self.state, loginURL, running)
        self.state = state; loginURL = login; if let proxy { self.proxy = proxy }
        if before != (self.state, loginURL, running) { NotificationCenter.default.post(name: Tailnet.changed, object: nil) }
    }

    private static func isHive(_ n: String) -> Bool { n.hasPrefix("hive") && !n.hasPrefix("hive-app") && !n.hasPrefix("hive-phone") && !n.hasPrefix("hive-browser") }
    private static func rank(_ n: String) -> (Int, String) {
        if n == "hive" { return (0, n) }
        if n.hasPrefix("hive-"), !n.dropFirst(5).isEmpty, n.dropFirst(5).allSatisfy(\.isNumber) { return (1, n) }
        if n == "hive-server" || n.hasPrefix("hive-server-") { return (2, n) }
        return (3, n)
    }
    private static func hosts(_ p: [String: Any], magicDNS: Bool) -> [String] {
        var o: [String] = []
        if magicDNS, var d = p["DNSName"] as? String { if d.hasSuffix(".") { d.removeLast() }; if !d.isEmpty { o.append(d) } }
        for ip in p["TailscaleIPs"] as? [String] ?? [] where !ip.isEmpty && !ip.contains(":") && !o.contains(ip) { o.append(ip) }
        return o
    }
    static func hives(in st: [String: Any], savedHost: String? = nil) -> [String] { hiveTargets(in: st, savedHost: savedHost).compactMap(\.first) }
    static func hiveTargets(in st: [String: Any], savedHost: String? = nil) -> [[String]] {
        if let savedHost { return [[savedHost]] }
        let mdns = (st["CurrentTailnet"] as? [String: Any])?["MagicDNSEnabled"] as? Bool ?? true
        return (st["Peer"] as? [String: Any] ?? [:]).values.compactMap { $0 as? [String: Any] }.compactMap { p -> ((Int, String), [String])? in
            let n = (p["HostName"] as? String ?? "").lowercased()
            guard p["Online"] as? Bool == true, isHive(n) else { return nil }
            let hs = hosts(p, magicDNS: mdns); return hs.isEmpty ? nil : (rank(n), hs)
        }.sorted { $0.0 < $1.0 }.map(\.1)
    }
    static func offlineHives(in st: [String: Any]) -> [String] {
        (st["Peer"] as? [String: Any] ?? [:]).values.compactMap { $0 as? [String: Any] }.compactMap { p -> ((Int, String), String)? in
            let raw = p["HostName"] as? String ?? "", n = raw.lowercased()
            guard p["Online"] as? Bool != true, isHive(n) else { return nil }
            return (rank(n), raw)
        }.sorted { $0.0 < $1.0 }.map(\.1)
    }
    private static func loopback(_ s: Int32) -> ProxyConfiguration? {
        var addr = [CChar](repeating: 0, count: 64), cred = [CChar](repeating: 0, count: 33), api = [CChar](repeating: 0, count: 33)
        guard tailscale_loopback(s, &addr, addr.count, &cred, &api) == 0 else { return nil }
        let a = String(cString: addr)
        guard let c = a.lastIndex(of: ":"), let port = UInt16(a[a.index(after: c)...]), let p = NWEndpoint.Port(rawValue: port) else { return nil }
        let host = String(a[..<c]).trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        let proxy = ProxyConfiguration(socksv5Proxy: .hostPort(host: NWEndpoint.Host(host), port: p))
        proxy.applyCredential(username: "tsnet", password: String(cString: cred)); return proxy
    }
    private static func error(_ s: Int32) -> String { var b = [CChar](repeating: 0, count: 256); return tailscale_errmsg(s, &b, b.count) == 0 ? String(cString: b) : "unknown error" }
}
