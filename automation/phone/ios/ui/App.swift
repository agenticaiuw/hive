// HiveApp framework: Dashboard UI, WebSocket Link, P2P Pairing, and embedded Iroh QUIC proxy.
import CoreText
import Foundation
import HiveP2p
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
    private let connectBtn = UIButton(type: .system), reload = UIButton(type: .system), install = UIButton(type: .system), safari = UIButton(type: .system)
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
        Dashboard.pill(connectBtn, "Connect to Hive", primary: true)
        connectBtn.addAction(UIAction { [weak self] _ in self?.promptConnect() }, for: .touchUpInside)
        var r = UIButton.Configuration.plain()
        r.image = UIImage(systemName: "arrow.clockwise", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        r.baseForegroundColor = Dashboard.muted; r.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 12, bottom: 10, trailing: 0)
        reload.configuration = r; reload.accessibilityLabel = "Reload"
        reload.addAction(UIAction { [weak self] _ in Dashboard.taps += 1; guard let self else { return }; self.shown = nil; Link.shared.retryNow(); self.refresh() }, for: .touchUpInside)
        r.image = UIImage(systemName: "safari", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        safari.configuration = r; safari.accessibilityLabel = "Safari Extension"
        safari.addAction(UIAction { [weak self] _ in self?.showSafariExtension() }, for: .touchUpInside)
        Dashboard.pill(install, "Update Hive", primary: false)
        install.addAction(UIAction { [weak self] _ in self?.updateHive() }, for: .touchUpInside)
        for b in [install, connectBtn, reload, safari] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let top = UIStackView(arrangedSubviews: [status, safari, reload]); top.alignment = .center; top.spacing = 8
        for v in [connectBtn, install, UIView()] { actions.addArrangedSubview(v) }; actions.spacing = 8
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
        NotificationCenter.default.addObserver(forName: P2p.changed, object: nil, queue: .main) { [weak self] _ in self?.refresh() }
        refresh()
    }

    private func promptConnect() {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: "Connect to Hive", message: "Open Hive → Devices on your Hive Server and copy its pairing link (hive://…).", preferredStyle: .alert)
        a.addTextField { tf in
            tf.placeholder = "hive://…"
            tf.autocorrectionType = .no; tf.autocapitalizationType = .none; tf.keyboardType = .URL
            if let clip = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines),
               Pairing.parseTicket(clip)?.code.isEmpty == false { tf.text = clip }
        }
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        a.addAction(UIAlertAction(title: "Connect", style: .default) { _ in
            let raw = a.textFields?.first?.text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !raw.isEmpty { Link.shared.pair(ticket: raw) }
        })
        present(a, animated: true)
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

    // The extension ships inside this app; iOS only lets people switch it on in Settings.
    private func showSafariExtension() {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: "Safari Extension", message: "Hive’s mobile Safari extension is bundled inside this app. Enable it in Settings → Apps → Safari → Extensions → Hive.", preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        a.addAction(UIAlertAction(title: "Open Settings", style: .default) { _ in
            if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
        })
        present(a, animated: true)
    }

    private func showNotice(_ title: String, _ message: String) {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: title, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default)); present(a, animated: true)
    }

    private func refresh() {
        let link = Link.shared
        status.text = link.connected ? link.pairing?.label : link.summary; status.textColor = link.connected ? Dashboard.faint : Dashboard.muted
        connectBtn.isHidden = link.connected
        connectBtn.configuration?.title = link.pairing == nil ? "Connect to Hive" : "Switch Server"
        install.isHidden = link.update == nil; actions.isHidden = connectBtn.isHidden && install.isHidden
        control.text = link.control; card.isHidden = link.calls != nil || link.control.isEmpty
        guard let p = link.pairing, let dash = link.dashboardURL, shown != dash else { return }
        shown = dash; page = "loading \(p.label)"; reload.configuration?.showsActivityIndicator = true
        web.load(URLRequest(url: dash, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30))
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
    private(set) var pairing: Pairing?, connected = false, refused = false, update: URL?, pairNote = ""
    private var session: URLSession?, socket: URLSessionWebSocketTask?, failing = false, retry = 0, busy = false
    private(set) var activeBase: URL?
    static var version: String { (Bundle.main.object(forInfoDictionaryKey: "HiveVersion") as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "dev" }

    var dashboardURL: URL? {
        guard let p = pairing, let base = activeBase else { return nil }
        let encoded = p.token.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? p.token
        return URL(string: "\(base.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")))/#key=\(encoded)")
    }

    @objc public func start() {
        pairing = Pairing.load()
        connect()
        checkPublishedUpdate()
        Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            guard let ws = self?.socket else { return }
            ws.sendPing { err in DispatchQueue.main.async { guard let self else { return }; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
        }
    }

    private func checkPublishedUpdate() {
        guard let url = URL(string: "https://agenticaiuw.github.io/hive/phone.json") else { return }
        let cur = Int((Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String) ?? "") ?? 0
        URLSession.shared.dataTask(with: url) { [weak self] data, _, _ in
            guard let data, let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
                  let bld = obj["build"] as? Int, bld > cur,
                  let raw = obj["install"] as? String, let u = URL(string: raw), u.scheme == "itms-services" else { return }
            DispatchQueue.main.async { self?.update = u; self?.changed() }
        }.resume()
    }

    func retryNow() {
        if socket == nil, pairing != nil { connect() }
    }

    func pair(ticket raw: String) {
        guard !busy else { return }
        guard let t = Pairing.parseTicket(raw), !t.code.isEmpty else {
            pairNote = "Paste a valid hive://<id>#<code> link from Hive → Devices."
            changed(); return
        }
        busy = true; pairNote = "Connecting peer-to-peer…"; changed()
        DispatchQueue.global().async { [weak self] in
            guard let base = P2p.shared.start(endpointId: t.endpointId) else {
                DispatchQueue.main.async {
                    self?.busy = false
                    self?.pairNote = "P2P failed: \(P2p.shared.lastError)"
                    self?.changed()
                }
                return
            }
            var r = URLRequest(url: base.appendingPathComponent("api/pair/phone"))
            r.httpMethod = "POST"
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try? JSONSerialization.data(withJSONObject: ["code": t.code, "kind": "phone", "name": UIDevice.current.name])
            let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 20
            URLSession(configuration: cfg).dataTask(with: r) { data, res, err in
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.busy = false
                    if let err { self.pairNote = "Couldn't reach Hive Server: \(err.localizedDescription)"; self.changed(); return }
                    let st = (res as? HTTPURLResponse)?.statusCode ?? 0
                    let obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
                    guard st == 200, let tok = obj["token"] as? String, tok.count >= 40 else {
                        self.pairNote = (obj["error"] as? String) ?? "Hive Server refused pairing (HTTP \(st))."
                        self.changed(); return
                    }
                    let found = Pairing(endpointId: t.endpointId, token: tok)
                    found.save(); self.pairNote = ""; self.adopt(found)
                }
            }.resume()
        }
    }

    private func adopt(_ found: Pairing) {
        pairing = found; update = nil; refused = false; failing = false; retry = 0; connected = false; activeBase = nil
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); session?.invalidateAndCancel(); session = nil
        changed(); connect()
    }

    private func connect() {
        guard socket == nil, let p = pairing else { return }
        DispatchQueue.global().async { [weak self] in
            guard let base = P2p.shared.start(endpointId: p.endpointId) else {
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.pairNote = "P2P failed: \(P2p.shared.lastError)"; self.changed()
                }
                return
            }
            DispatchQueue.main.async {
                guard let self, self.socket == nil, self.pairing == p else { return }
                self.activeBase = base; self.changed()
                if self.session == nil {
                    let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 25; cfg.timeoutIntervalForResource = 30
                    self.session = URLSession(configuration: cfg, delegate: self, delegateQueue: .main)
                }
                var comps = URLComponents(url: base.appendingPathComponent("phone/device"), resolvingAgainstBaseURL: false)!
                comps.scheme = "ws"
                var r = URLRequest(url: comps.url!)
                r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("phone:iphone", forHTTPHeaderField: "X-Hive-Node")
                r.setValue(Link.version, forHTTPHeaderField: "X-Hive-Version"); r.setValue(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String, forHTTPHeaderField: "X-Hive-Build")
                r.setValue("\(Link.protocolVersion)", forHTTPHeaderField: "X-Hive-Protocol")
                let ws = self.session!.webSocketTask(with: r); ws.maximumMessageSize = 2 << 20; self.socket = ws; ws.resume(); self.receive(ws)
            }
        }
    }

    public func urlSession(_ s: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol p: String?) {
        guard webSocketTask == socket else { return }
        connected = true; failing = false; retry = 0; refused = false; changed(); sendDeveloperIdentity()
    }

    @objc public func saveDeveloperIdentity(_ device: String) { UserDefaults.standard.set(device, forKey: "HiveIdentityToSend"); sendDeveloperIdentity() }

    private func sendDeveloperIdentity() {
        guard connected, let dev = UserDefaults.standard.string(forKey: "HiveIdentityToSend"), let p = pairing, let base = activeBase, let session,
              let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first,
              let id = try? Data(contentsOf: docs.appendingPathComponent("developer-pairing.plist")) else { return }
        var r = URLRequest(url: base.appendingPathComponent("phone/bootstrap/\(dev)"))
        r.httpMethod = "POST"; r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("application/x-plist", forHTTPHeaderField: "Content-Type"); r.httpBody = id
        session.dataTask(with: r) { _, res, _ in if let c = (res as? HTTPURLResponse)?.statusCode, c == 200 || c == 409 { UserDefaults.standard.removeObject(forKey: "HiveIdentityToSend") } }.resume()
    }

    private func changed() { NotificationCenter.default.post(name: P2p.changed, object: nil) }

    var summary: String {
        if !pairNote.isEmpty { return pairNote }
        guard let p = pairing else { return "Tap Connect to Hive and paste your pairing link from Devices." }
        if refused { return "\(p.label) turned this phone down. Tap Connect to Hive with a fresh link." }
        return connected ? "Connected to \(p.label)." : "Connecting peer-to-peer to \(p.label)…"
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

struct Ticket: Equatable { let endpointId: String; let code: String }

struct Pairing: Equatable {
    static var saved: URL { URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Documents/phone-relay.json") }
    let endpointId: String; let token: String
    var label: String { "iroh:\(endpointId.prefix(8))…" }

    static func isHex64(_ s: String) -> Bool {
        s.count == 64 && s.utf8.allSatisfy { ($0 >= 48 && $0 <= 57) || ($0 >= 97 && $0 <= 102) }
    }

    static func parseTicket(_ raw: String) -> Ticket? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let rest: String
        if s.lowercased().hasPrefix("hive://") { rest = String(s.dropFirst(7)) }
        else if s.lowercased().hasPrefix("iroh://") { rest = String(s.dropFirst(7)) }
        else { rest = s }
        let host: String; let code: String
        if let i = rest.firstIndex(of: "#") {
            host = String(rest[..<i]); code = String(rest[rest.index(after: i)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        } else if let i = rest.firstIndex(of: "?") {
            host = String(rest[..<i])
            let qs = String(rest[rest.index(after: i)...])
            code = qs.split(separator: "&").first(where: { $0.hasPrefix("code=") }).map { String($0.dropFirst(5)).trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        } else {
            host = rest; code = ""
        }
        let id = host.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        guard isHex64(id) else { return nil }
        return Ticket(endpointId: id, code: code)
    }

    static func checked(_ json: Any?) -> Pairing? {
        guard let d = json as? [String: Any], let tok = d["token"] as? String, (40...512).contains(tok.count) else { return nil }
        let rawId = (d["endpoint_id"] as? String) ?? (d["url"] as? String) ?? ""
        guard let t = parseTicket(rawId) else { return nil }
        return Pairing(endpointId: t.endpointId, token: tok)
    }

    static func load() -> Pairing? { (try? Data(contentsOf: saved)).flatMap { checked(try? JSONSerialization.jsonObject(with: $0)) } }
    func save() { try? (try? JSONSerialization.data(withJSONObject: ["endpoint_id": endpointId, "token": token]))?.write(to: Pairing.saved, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication]) }
}

final class P2p {
    static let shared = P2p()
    static let changed = Notification.Name("hive.changed")
    private let lock = NSLock()
    private(set) var activeId = "", port = 0, lastError = ""
    var running: Bool { port > 0 }

    func start(endpointId: String) -> URL? {
        let id = endpointId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        lock.lock(); defer { lock.unlock() }
        if id == activeId, port > 0 { return URL(string: "http://127.0.0.1:\(port)") }
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("p2p")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var err = [CChar](repeating: 0, count: 256)
        let p = Int(hive_p2p_start(dir.path, id, &err, err.count))
        if p > 0 {
            activeId = id; port = p; lastError = ""
            DispatchQueue.main.async { NotificationCenter.default.post(name: P2p.changed, object: nil) }
            return URL(string: "http://127.0.0.1:\(p)")
        }
        lastError = String(cString: err)
        DispatchQueue.main.async { NotificationCenter.default.post(name: P2p.changed, object: nil) }
        return nil
    }
}
