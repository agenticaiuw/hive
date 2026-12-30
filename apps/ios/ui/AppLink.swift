import Foundation
import Network
import UIKit

@objc(HiveLink) public final class Link: NSObject, URLSessionWebSocketDelegate {
    @objc public static let shared = Link()
    static let changed = Notification.Name("hive.changed")
#if !HIVE_APPSTORE
    static let developerPairingSynced = Notification.Name("hive.developerPairingSynced")
#endif
    static let protocolVersion = 1
#if !HIVE_APPSTORE
    var calls: ((String, String, String, @escaping (Int, String) -> Void) -> Void)? { didSet { if calls != nil { phoneControlPrompted = false } else { phoneControlKeepAliveActive = false }; syncKeepAlive(); changed() } }
    @objc public var control = "" { didSet { changed() } }
    @objc public var onRequestPhoneControl: (() -> Void)?
    static let autoStartControlKey = "HiveAutoStartPhoneControlOnRequest"
    var phoneControlRequested = false, phoneControlPrompted = false
    var update: URL?, latestInstallURL: URL?
    var lastUpdateCheckAt: Date = .distantPast, pairingKeepAliveRequested = false, phoneControlKeepAliveActive = false
    @objc public var autoStartPhoneControl: Bool {
        get { UserDefaults.standard.bool(forKey: Self.autoStartControlKey) }
        set { UserDefaults.standard.set(newValue, forKey: Self.autoStartControlKey); changed() }
    }
    @objc public func requestPhoneControl() {
        phoneControlPrompted = false; phoneControlRequested = true
        if calls == nil && control.isEmpty { control = "Starting phone control…" }
        changed()
        onRequestPhoneControl?()
    }
    func dismissPhoneControlPrompt() {
        phoneControlPrompted = false
        if !phoneControlRequested { control = "" }
        changed()
    }
#endif
    var pairing: Pairing?, wsConnected = false, httpConnected = false, hostOffline = false, refused = false, wsRefused = false, pairNote = "", migrationReason: PairingMigrationReason?
    let socketLock = NSLock(), wsDispatchQueue = DispatchQueue(label: "app.hive.ws", qos: .userInitiated)
    lazy var wsQueue: OperationQueue = { let q = OperationQueue(); q.name = "app.hive.ws"; q.maxConcurrentOperationCount = 1; q.underlyingQueue = wsDispatchQueue; return q }()
    var wsSession: URLSession?, httpSession: URLSession?, _socket: URLSessionWebSocketTask?, failing = false, retry = 0, busy = false, probeGen = 0, infoCheckedFor: String?
    var socket: URLSessionWebSocketTask? { get { socketLock.lock(); defer { socketLock.unlock() }; return _socket } set { socketLock.lock(); _socket = newValue; socketLock.unlock() } }
    var reconnectWork: DispatchWorkItem?, probeWork: DispatchWorkItem?, observersInstalled = false, wsPingPending = false, pathMonitor: NWPathMonitor?
    var activeBase: URL?
    static var version: String { (Bundle.main.object(forInfoDictionaryKey: "HiveVersion") as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "dev" }
    var connected: Bool { wsConnected || (httpConnected && !hostOffline && !refused) }
    var needsReconnect: Bool { migrationReason != nil || refused }
    var hasPreservedToken: Bool { Pairing.loadPreservedToken() != nil }
    var pairingInProgress: Bool { busy }
    var isSilentMigrationNote: Bool { migrationReason != nil && (pairNote == "Connection expired — pair again." || pairNote == "Server unreachable — pair again.") }
    var reconnectTitle: String { needsReconnect ? "Reconnect to Hive" : "Pair with Hive" }
    var reconnectGuidance: String { "Open Settings → Devices on your computer." }
    var dashboardURL: URL? {
        guard let p = pairing, let base = activeBase else { return nil }
        return URL(string: "\(base.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")))/#key=\(p.token.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? p.token)")
    }

    @objc public func start() {
        HiveShortcuts.updateAppShortcutParameters()
        let boot = Pairing.loadAndMigrate(); pairing = boot.pairing; migrationReason = boot.migrationReason; pairNote = boot.note ?? ""
        if !observersInstalled {
            observersInstalled = true
            for n in [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification] { NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { [weak self] _ in self?.appDidBecomeActive() } }
#if !HIVE_APPSTORE
            NotificationCenter.default.addObserver(forName: UIApplication.willResignActiveNotification, object: nil, queue: .main) { [weak self] _ in self?.appWillResignActive() }
            NotificationCenter.default.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in self?.appDidEnterBackground() }
#endif
            NotificationCenter.default.addObserver(forName: UserDefaults.didChangeNotification, object: nil, queue: .main) { [weak self] _ in self?.syncManagedConfig() }
            let mon = NWPathMonitor()
            mon.pathUpdateHandler = { [weak self] path in
                guard path.status == .satisfied else { return }
                DispatchQueue.main.async { guard let self, self.pairing != nil, !self.wsConnected else { return }; self.retry = 0; self.retryNow() }
            }
            mon.start(queue: DispatchQueue.global(qos: .utility)); pathMonitor = mon
        }
        if pairing != nil { connect() } else { changed() }
        syncManagedConfig()
#if !HIVE_APPSTORE
        checkPublishedUpdate()
#endif
        if UserDefaults.standard.bool(forKey: WakeWordListener.prefKey) { WakeWordListener.shared.setEnabled(true) { _ in } }
        Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            guard let self else { return }
            if let ws = self.socket {
                if self.wsPingPending { self.wsPingPending = false; self.reconnect(ws); return }
                self.wsPingPending = true
                ws.sendPing { [weak self] err in DispatchQueue.main.async { guard let self, ws == self.socket else { return }; self.wsPingPending = false; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
            } else if self.pairing != nil && !self.refused {
                if self.reconnectWork == nil { self.connect() } else { self.probeServerNow() }
            }
        }
    }

    @objc public func appDidBecomeActive() {
        syncManagedConfig()
#if !HIVE_APPSTORE
        phoneControlKeepAliveActive = false; syncKeepAlive()
        if Date().timeIntervalSince(lastUpdateCheckAt) > 300 { checkPublishedUpdate() }
#endif
        guard pairing != nil else { return }; retry = 0; retryNow(); probeServerNow()
    }
    @discardableResult @objc public func handleOpenURL(_ url: URL) -> Bool {
        let raw = url.absoluteString.trimmingCharacters(in: .whitespacesAndNewlines)
#if !HIVE_APPSTORE
        if url.scheme?.lowercased() == "hive" {
            let host = (url.host ?? "").lowercased(), p = url.path.lowercased()
            if host == "phone-control" || host == "automation" || p.contains("phone-control") || p.contains("automation") {
                requestPhoneControl(); return true
            }
        }
#endif
        guard let t = Pairing.parseTicket(raw), !t.code.isEmpty || hasPreservedToken else { return false }
        pair(ticket: raw); return true
    }
    private func syncManagedConfig() {
#if !HIVE_APPSTORE
        if PairingStore.shared.loadManagedDeveloperPairing() != nil,
           let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first {
            let idURL = docs.appendingPathComponent("developer-pairing.plist")
            if !FileManager.default.fileExists(atPath: idURL.path), restoreDeveloperPairingIfNeeded(toPath: idURL.path) {
                NotificationCenter.default.post(name: Link.developerPairingSynced, object: nil)
            }
        }
#endif
        guard let m = Pairing.loadManaged(fallbackToken: pairing?.token ?? Pairing.loadPreservedToken()), Pairing.isUsableURL(m.url) else { return }
        if pairing == nil || (pairing?.url != m.url && m.url.lowercased().hasPrefix("https://")) { m.save(); migrationReason = nil; pairNote = ""; adopt(m) }
    }

#if !HIVE_APPSTORE
    func checkPublishedUpdate(_ completion: ((URL?) -> Void)? = nil) {
        lastUpdateCheckAt = Date()
        guard let url = URL(string: "https://hive-releases.pages.dev/phone.json?t=\(Int(Date().timeIntervalSince1970))") else { completion?(nil); return }
        let cur = Int((Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String) ?? "") ?? 0
        var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        req.setValue("no-cache", forHTTPHeaderField: "Cache-Control")
        URLSession.shared.dataTask(with: req) { [weak self] data, _, _ in
            guard let data, let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any], let raw = obj["install"] as? String, let u = URL(string: raw), u.scheme == "itms-services" else { DispatchQueue.main.async { completion?(nil) }; return }
            DispatchQueue.main.async { self?.latestInstallURL = u; if (obj["build"] as? Int ?? 0) > cur { self?.update = u }; self?.changed(); completion?(u) }
        }.resume()
    }
#endif

    func retryNow() {
        reconnectWork?.cancel(); reconnectWork = nil; guard pairing != nil else { return }
        guard let ws = socket else { connect(); return }
        probeServerNow()
        if !wsPingPending {
            wsPingPending = true
            ws.sendPing { [weak self] err in DispatchQueue.main.async { guard let self, ws == self.socket else { return }; self.wsPingPending = false; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
        }
    }

    func disconnect() {
        Pairing.clear()
#if !HIVE_APPSTORE
        update = nil; pairingKeepAliveRequested = false; phoneControlKeepAliveActive = false; syncKeepAlive()
#endif
        reconnectWork?.cancel(); reconnectWork = nil; probeWork?.cancel(); probeWork = nil; probeGen += 1
        pairing = nil; migrationReason = nil; refused = false; failing = false; hostOffline = false; retry = 0; wsConnected = false; httpConnected = false; activeBase = nil; infoCheckedFor = nil; pairNote = ""
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); wsSession?.invalidateAndCancel(); wsSession = nil; httpSession?.invalidateAndCancel(); httpSession = nil; changed()
    }

    func pair(ticket raw: String) { pair(ticket: raw, redirectsLeft: 2) }
    private func pair(ticket raw: String, redirectsLeft: Int) {
        guard !busy else { return }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if Pairing.isLegacyPeerURL(trimmed) { pairNote = "Link expired — scan a new QR code."; changed(); return }
        guard let t = Pairing.parseTicket(trimmed) else { pairNote = "Invalid pairing link."; changed(); return }
        guard Pairing.isUsableURL(t.url), let base = URL(string: t.url) else { pairNote = "Local address isn’t reachable from iPhone."; changed(); return }
        let existingTok = t.code.isEmpty ? (pairing?.token ?? Pairing.loadPreservedToken()) : nil
        if t.code.isEmpty && existingTok == nil { pairNote = "Link is missing a pairing code."; changed(); return }
        busy = true; pairNote = t.code.isEmpty ? "Reconnecting…" : "Pairing…"; changed()
        var r = URLRequest(url: base.appendingPathComponent(t.code.isEmpty ? "api/login" : "api/pair/phone")); r.httpMethod = "POST"; r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let tok = existingTok { r.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization"); r.httpBody = safeJSONData(["token": tok]) }
        else { r.httpBody = safeJSONData(["code": t.code, "kind": "phone", "name": UIDevice.current.name]) }
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 20
        URLSession(configuration: cfg).dataTask(with: r) { [weak self] data, res, err in
            DispatchQueue.main.async {
                guard let self else { return }; self.busy = false
                if let err { self.pairNote = "Couldn’t reach server: \(err.localizedDescription)"; self.changed(); return }
                let http = res as? HTTPURLResponse, st = http?.statusCode ?? 0, obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
                if st == 410, redirectsLeft > 0, let next = Pairing.canonicalURL(fromStatus: st, headers: http?.allHeaderFields ?? [:], body: obj, currentURL: t.url) { self.pair(ticket: t.code.isEmpty ? next : "\(next)#\(t.code)", redirectsLeft: redirectsLeft - 1); return }
                let tok = existingTok ?? (obj["token"] as? String ?? "")
                guard st == 200, tok.count >= 40 else { self.pairNote = t.code.isEmpty ? "Scan a fresh QR code or paste your link." : ((obj["error"] as? String) ?? "Pairing failed (HTTP \(st))."); self.changed(); return }
                let found = Pairing(url: Pairing.canonicalURL(fromStatus: st, headers: http?.allHeaderFields ?? [:], body: obj, currentURL: t.url) ?? t.url, token: tok)
                found.save(); self.migrationReason = nil; self.pairNote = ""; self.adopt(found)
            }
        }.resume()
    }

    func adopt(_ found: Pairing) {
#if !HIVE_APPSTORE
        update = nil
#endif
        reconnectWork?.cancel(); reconnectWork = nil; probeWork?.cancel(); probeWork = nil; probeGen += 1
        pairing = found; migrationReason = nil; refused = false; failing = false; hostOffline = false; retry = 0; wsConnected = false; httpConnected = false; activeBase = nil; infoCheckedFor = nil
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); wsSession?.invalidateAndCancel(); wsSession = nil; httpSession?.invalidateAndCancel(); httpSession = nil; changed(); connect()
    }

    func ensureHTTPSession() -> URLSession {
        if let s = httpSession { return s }
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 20; cfg.timeoutIntervalForResource = 30; cfg.httpShouldSetCookies = true; cfg.httpCookieAcceptPolicy = .always
        let s = URLSession(configuration: cfg); httpSession = s; return s
    }

    func connect() {
        guard socket == nil, let p = pairing else { return }
        guard Pairing.isUsableURL(p.url), let base = p.baseURL else {
            let boot = Pairing.loadAndMigrate(); if let recovered = boot.pairing, recovered != p { adopt(recovered); return }
            pairing = nil; migrationReason = boot.migrationReason ?? .unreachableLoopback; pairNote = boot.note ?? "Pair again to reconnect."; changed(); return
        }
        activeBase = base; changed(); probeServerNow()
        if wsSession == nil { let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 25; cfg.waitsForConnectivity = true; wsSession = URLSession(configuration: cfg, delegate: self, delegateQueue: wsQueue) }
        var comps = URLComponents(url: base.appendingPathComponent("phone/device"), resolvingAgainstBaseURL: false)!; comps.scheme = base.scheme == "https" ? "wss" : "ws"
        var r = URLRequest(url: comps.url!)
        r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("phone:iphone", forHTTPHeaderField: "X-Hive-Node")
        r.setValue(Link.version, forHTTPHeaderField: "X-Hive-Version"); r.setValue(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String, forHTTPHeaderField: "X-Hive-Build"); r.setValue("\(Link.protocolVersion)", forHTTPHeaderField: "X-Hive-Protocol")
#if HIVE_APPSTORE
        r.setValue("appstore", forHTTPHeaderField: "X-Hive-Edition")
#else
        r.setValue("poweruser", forHTTPHeaderField: "X-Hive-Edition")
#endif
        let ws = wsSession!.webSocketTask(with: r); ws.maximumMessageSize = 16 << 20; socket = ws; ws.resume(); receive(ws)
    }
}
