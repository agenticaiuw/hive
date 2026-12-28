// Upgrade-resilient Hive pairing storage (Keychain + UserDefaults + Documents),
// legacy iroh:/loopback auto-migration, Managed App Config sync, and 410/edge_url discovery.
import AVFoundation
import Foundation
import Security
import UIKit

func safeJSONData(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> Data? {
    guard JSONSerialization.isValidJSONObject(obj) else { return nil }
    return try? JSONSerialization.data(withJSONObject: obj, options: options) // @rule-exempt:hive.no-raw-swift-json-serialization reason="validated by isValidJSONObject inside safeJSONData"
}
func safeJSONString(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> String? { safeJSONData(obj, options: options).flatMap { String(data: $0, encoding: .utf8) } }

enum PairingMigrationReason: Equatable { case legacyIroh, unreachableLoopback }
struct PairingLoadResult: Equatable { let pairing: Pairing?; let migrationReason: PairingMigrationReason?; let preservedToken: String?; let note: String? }

protocol PairingKeychain { func read(account: String) -> Data?; func write(_ data: Data, account: String); func delete(account: String) }

struct SystemKeychain: PairingKeychain {
    let service: String
    init(service: String = "app.hive.pairing") { self.service = service }
    private func q(_ a: String) -> [String: Any] { [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: a] }
    func read(account: String) -> Data? {
        var m = q(account); m[kSecReturnData as String] = kCFBooleanTrue; m[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: AnyObject?; return SecItemCopyMatching(m as CFDictionary, &out) == errSecSuccess ? (out as? Data) : nil
    }
    func write(_ data: Data, account: String) {
        let base = q(account), attrs: [String: Any] = [kSecValueData as String: data, kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlock]
        if SecItemUpdate(base as CFDictionary, attrs as CFDictionary) == errSecItemNotFound {
            var add = base; add[kSecValueData as String] = data; add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
            if SecItemAdd(add as CFDictionary, nil) == errSecDuplicateItem { _ = SecItemDelete(base as CFDictionary); _ = SecItemAdd(add as CFDictionary, nil) }
        }
    }
    func delete(account: String) { _ = SecItemDelete(q(account) as CFDictionary) }
}

final class PairingStore {
    static let shared = PairingStore()
    static let urlKey = "HivePairingURL", tokKey = "HivePairingToken", edgeKey = "HiveLastEdgeURL", preservedKey = "HivePreservedToken", managedKey = "com.apple.configuration.managed"
    static let devPairingKey = "developer_pairing_plist", devPairingUdidKey = "developer_pairing_udid"
    static let devPairingB64Key = "developer_pairing_b64", autoStartManagedKey = "auto_start_phone_control"
    let savedFile: URL, defaults: UserDefaults, keychain: PairingKeychain, allowLoopback: Bool
    init(savedFile: URL = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Documents/phone-relay.json"),
         defaults: UserDefaults = .standard, keychain: PairingKeychain = SystemKeychain(), allowLoopback: Bool = Pairing.defaultAllowLoopback) {
        self.savedFile = savedFile; self.defaults = defaults; self.keychain = keychain; self.allowLoopback = allowLoopback
    }
    private func validTok(_ s: String?) -> String? { s.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.flatMap { (40...512).contains($0.count) ? $0 : nil } }
    private func validEdge(_ s: String?) -> String? {
        guard let u = s.flatMap(Pairing.parseTicket)?.url, u.lowercased().hasPrefix("https://"), !Pairing.isLoopbackURL(u) else { return nil }; return u
    }
    func savePreservedToken(_ tok: String) { guard let t = validTok(tok) else { return }; defaults.set(t, forKey: Self.preservedKey); keychain.write(Data(t.utf8), account: "preserved_token") }
    func loadPreservedToken() -> String? { keychain.read(account: "preserved_token").flatMap { validTok(String(data: $0, encoding: .utf8)) } ?? validTok(defaults.string(forKey: Self.preservedKey)) ?? validTok(defaults.string(forKey: Self.tokKey)) }
    static func isValidDeveloperPairingPlist(_ data: Data) -> Bool {
        guard !data.isEmpty,
              let plist = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
              let priv = plist["private_key"] as? Data, !priv.isEmpty,
              let pub = plist["public_key"] as? Data, !pub.isEmpty,
              let ident = plist["identifier"] as? String, !ident.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return true
    }
    func saveDeveloperPairing(_ data: Data, udid: String? = nil) {
        guard !data.isEmpty else { return }
        keychain.write(data, account: Self.devPairingKey)
        if let u = udid?.trimmingCharacters(in: .whitespacesAndNewlines), !u.isEmpty { keychain.write(Data(u.utf8), account: Self.devPairingUdidKey) }
    }
    func loadDeveloperPairing() -> (data: Data, udid: String?)? {
        guard let data = keychain.read(account: Self.devPairingKey), !data.isEmpty else { return nil }
        let udid = keychain.read(account: Self.devPairingUdidKey).flatMap { String(data: $0, encoding: .utf8) }?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (data, udid?.isEmpty == true ? nil : udid)
    }
    func loadManagedDeveloperPairing() -> (data: Data, udid: String?)? {
        guard let cfg = defaults.dictionary(forKey: Self.managedKey) else { return nil }
        let rawData: Data? = (cfg["developer_pairing"] as? Data) ?? (cfg[Self.devPairingB64Key] as? String).flatMap { Data(base64Encoded: $0, options: .ignoreUnknownCharacters) }
        guard let data = rawData, Self.isValidDeveloperPairingPlist(data) else { return nil }
        let udid = (cfg[Self.devPairingUdidKey] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanUdid = udid?.isEmpty == true ? nil : udid
        saveDeveloperPairing(data, udid: cleanUdid)
        return (data, cleanUdid)
    }
    func loadManagedAutoStart() -> Bool? {
        guard let cfg = defaults.dictionary(forKey: Self.managedKey), let raw = cfg[Self.autoStartManagedKey] else { return nil }
        if let b = raw as? Bool { return b }
        if let n = raw as? NSNumber { return n.boolValue }
        if let s = raw as? String {
            switch s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "1", "true", "yes": return true
            case "0", "false", "no": return false
            default: return nil
            }
        }
        return nil
    }
    func recordEdgeURL(_ raw: String) { guard let u = validEdge(raw) else { return }; defaults.set(u, forKey: Self.edgeKey); keychain.write(Data(u.utf8), account: "last_edge_url") }
    func loadLastEdgeURL() -> String? { keychain.read(account: "last_edge_url").flatMap { validEdge(String(data: $0, encoding: .utf8)) } ?? validEdge(defaults.string(forKey: Self.edgeKey)) }
    func save(_ p: Pairing) {
        guard Pairing.isUsableURL(p.url, allowLoopback: allowLoopback), let tok = validTok(p.token) else { return }
        let url = p.url.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        if let data = safeJSONData(["url": url, "token": tok]) {
            try? FileManager.default.createDirectory(at: savedFile.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? data.write(to: savedFile, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication]); keychain.write(data, account: "active")
        }
        defaults.set(url, forKey: Self.urlKey); defaults.set(tok, forKey: Self.tokKey); savePreservedToken(tok); recordEdgeURL(url)
    }
    func clear() {
        try? FileManager.default.removeItem(at: savedFile)
        for k in [Self.urlKey, Self.tokKey, Self.preservedKey] { defaults.removeObject(forKey: k) }
        keychain.delete(account: "active"); keychain.delete(account: "preserved_token")
    }
    func loadManaged(fallbackToken: String? = nil) -> Pairing? {
        guard let cfg = defaults.dictionary(forKey: Self.managedKey), let tok = validTok(cfg["token"] as? String) ?? validTok(fallbackToken) else { return nil }
        for k in ["edge_url", "server_url", "url", "server", "ticket"] {
            if let raw = cfg[k] as? String, let t = Pairing.parseTicket(raw), Pairing.isUsableURL(t.url, allowLoopback: allowLoopback) { return Pairing(url: t.url, token: tok) }
        }
        return nil
    }
    private func loadBackup() -> Pairing? {
        if let d = keychain.read(account: "active"), let p = Pairing.checked(try? JSONSerialization.jsonObject(with: d), allowLoopback: allowLoopback) { return p }
        if let u = defaults.string(forKey: Self.urlKey), let t = defaults.string(forKey: Self.tokKey) { return Pairing.checked(["url": u, "token": t], allowLoopback: allowLoopback) }
        return nil
    }
    func loadAndMigrate() -> PairingLoadResult {
        var reason: PairingMigrationReason?; var filePairing: Pairing?; var tokens: [String] = []
        if let raw = try? Data(contentsOf: savedFile), let obj = try? JSONSerialization.jsonObject(with: raw) as? [String: Any] {
            if let tok = validTok(obj["token"] as? String) { tokens.append(tok) }
            if let ok = Pairing.checked(obj, allowLoopback: allowLoopback) { filePairing = ok }
            else {
                let u = (obj["url"] as? String) ?? (obj["server"] as? String) ?? ""
                if Pairing.isLegacyPeerURL(u) || (obj["endpointId"] as? String)?.isEmpty == false { reason = .legacyIroh }
                else if !allowLoopback && Pairing.isLoopbackURL(u) { reason = .unreachableLoopback }
            }
        }
        if filePairing == nil, reason == nil, let du = defaults.string(forKey: Self.urlKey) {
            if Pairing.isLegacyPeerURL(du) { reason = .legacyIroh } else if !allowLoopback && Pairing.isLoopbackURL(du) { reason = .unreachableLoopback }
        }
        if let d = keychain.read(account: "active"), let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any], let kt = validTok(obj["token"] as? String) { tokens.append(kt) }
        if let t = loadPreservedToken() { tokens.append(t) }
        let preserved = tokens.first; if let preserved { savePreservedToken(preserved) }
        if let m = loadManaged(fallbackToken: preserved), filePairing == nil || (m.url.lowercased().hasPrefix("https://") && filePairing?.url.lowercased().hasPrefix("https://") == false) {
            save(m); return PairingLoadResult(pairing: m, migrationReason: nil, preservedToken: m.token, note: nil)
        }
        if let ok = filePairing { save(ok); return PairingLoadResult(pairing: ok, migrationReason: nil, preservedToken: ok.token, note: nil) }
        if let b = loadBackup() { let p = Pairing(url: b.url, token: preserved ?? b.token); save(p); return PairingLoadResult(pairing: p, migrationReason: nil, preservedToken: p.token, note: nil) }
        if let edge = loadLastEdgeURL(), let tok = preserved { let p = Pairing(url: edge, token: tok); save(p); return PairingLoadResult(pairing: p, migrationReason: nil, preservedToken: tok, note: nil) }
        if let reason {
            try? FileManager.default.removeItem(at: savedFile)
            if let du = defaults.string(forKey: Self.urlKey), Pairing.isLegacyPeerURL(du) || (!allowLoopback && Pairing.isLoopbackURL(du)) { defaults.removeObject(forKey: Self.urlKey) }
            let note = reason == .legacyIroh ? "Connection expired — pair again." : "Server unreachable — pair again."
            return PairingLoadResult(pairing: nil, migrationReason: reason, preservedToken: preserved, note: note)
        }
        return PairingLoadResult(pairing: nil, migrationReason: nil, preservedToken: preserved, note: nil)
    }
}

struct Ticket: Equatable { let url: String; let code: String }

struct Pairing: Equatable {
    static var saved: URL { PairingStore.shared.savedFile }
#if targetEnvironment(simulator)
    static let defaultAllowLoopback = true
#else
    static let defaultAllowLoopback = false
#endif
    let url: String; let token: String
    var baseURL: URL? { URL(string: url) }
    var label: String { baseURL?.host ?? url }
    static func isLegacyPeerURL(_ raw: String) -> Bool {
        let low = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if low.hasPrefix("iroh:") || low.hasPrefix("p2p://") { return true }
        guard low.hasPrefix("hive://") else { return false }
        return URLComponents(string: raw)?.queryItems?.first(where: { $0.name == "ticket" || $0.name == "url" })?.value.flatMap(parseTicket) == nil
    }
    static func isLoopbackURL(_ raw: String) -> Bool {
        guard let h = URLComponents(string: raw.trimmingCharacters(in: .whitespacesAndNewlines))?.host?.lowercased() else { return false }
        return h == "127.0.0.1" || h == "localhost" || h == "::1" || h == "[::1]" || h == "0.0.0.0"
    }
    static func isUsableURL(_ raw: String, allowLoopback: Bool = defaultAllowLoopback) -> Bool { parseTicket(raw).map { allowLoopback || !isLoopbackURL($0.url) } ?? false }
    static func parseTicket(_ raw: String) -> Ticket? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines), low = s.lowercased()
        if low.hasPrefix("hive://"), let c = URLComponents(string: s) {
            if let t = c.queryItems?.first(where: { $0.name == "ticket" })?.value.flatMap(parseTicket) { return t }
            if let t = c.queryItems?.first(where: { $0.name == "url" })?.value.flatMap(parseTicket) {
                let qc = c.queryItems?.first(where: { $0.name == "code" })?.value?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                return Ticket(url: t.url, code: t.code.isEmpty ? qc : t.code)
            }
            return nil
        }
        guard (low.hasPrefix("https://") || low.hasPrefix("http://")), var c = URLComponents(string: s),
              let sc = c.scheme?.lowercased(), (sc == "https" || sc == "http"), let h = c.host, !h.isEmpty else { return nil }
        let frag = c.fragment?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "", qc = c.queryItems?.first(where: { $0.name == "code" })?.value?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let rawCode = frag.isEmpty ? qc : frag; let code = rawCode.hasPrefix("code=") ? String(rawCode.dropFirst(5)) : rawCode
        c.fragment = nil; c.query = nil; let base = (c.string ?? "").trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        return !base.isEmpty ? Ticket(url: base, code: code) : nil
    }
    static func canonicalURL(fromStatus st: Int, headers: [AnyHashable: Any], body: [String: Any], currentURL: String, allowLoopback: Bool = defaultAllowLoopback) -> String? {
        let cur = currentURL.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let hdr = { (n: String) -> String? in headers.first { "\($0.key)".lowercased() == n.lowercased() }?.value as? String }
        let orig = { (r: String) -> String? in
            guard let t = parseTicket(r), var c = URLComponents(string: t.url), let sc = c.scheme?.lowercased(), let h = c.host, !h.isEmpty, sc == "https" || sc == "http" else { return nil }
            c.path = ""; c.query = nil; c.fragment = nil; return c.string?.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        }
        for cand in [body["moved_to"] as? String, hdr("X-Hive-Moved-To"), (st == 410 || st == 301 || st == 308) ? hdr("Location").flatMap(orig) : nil].compactMap({ $0 }) {
            if let t = parseTicket(cand), isUsableURL(t.url, allowLoopback: allowLoopback), t.url != cur { return t.url }
        }
        for cand in [hdr("X-Hive-Edge-URL"), hdr("X-Hive-Canonical-URL"), body["edge_url"] as? String, body["canonical_url"] as? String, body["worker_url"] as? String, body["address"] as? String, body["url"] as? String].compactMap({ $0 }) {
            if let t = parseTicket(cand), t.url.lowercased().hasPrefix("https://"), !isLoopbackURL(t.url), t.url != cur { return t.url }
        }
        return nil
    }
    static func checked(_ json: Any?, allowLoopback: Bool = defaultAllowLoopback) -> Pairing? {
        guard let d = json as? [String: Any], let tok = d["token"] as? String, (40...512).contains(tok.count),
              let t = parseTicket((d["url"] as? String) ?? ""), isUsableURL(t.url, allowLoopback: allowLoopback) else { return nil }
        return Pairing(url: t.url, token: tok)
    }
    static func loadManaged(fallbackToken: String? = nil) -> Pairing? { PairingStore.shared.loadManaged(fallbackToken: fallbackToken) }
    static func loadLastEdgeURL() -> String? { PairingStore.shared.loadLastEdgeURL() }
    static func loadPreservedToken() -> String? { PairingStore.shared.loadPreservedToken() }
    static func loadAndMigrate() -> PairingLoadResult { PairingStore.shared.loadAndMigrate() }
    static func load() -> Pairing? { PairingStore.shared.loadAndMigrate().pairing }
    func save() { PairingStore.shared.save(self) }
    static func clear() { PairingStore.shared.clear() }
}

// MARK: - QR pairing scanner & background keep-alive

final class QrScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let onScanned: (String) -> Void, onPasteFallback: () -> Void
    private let session = AVCaptureSession(), queue = DispatchQueue(label: "app.hive.qr"), hint = UILabel(), fbCard = UIView(), fbMsg = UILabel(), settingsBtn = UIButton(type: .system)
    private var preview: AVCaptureVideoPreviewLayer?, configured = false, handled = false
    init(onScanned: @escaping (String) -> Void, onPasteFallback: @escaping () -> Void) { self.onScanned = onScanned; self.onPasteFallback = onPasteFallback; super.init(nibName: nil, bundle: nil) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }
    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }
    override func viewDidLoad() {
        super.viewDidLoad(); overrideUserInterfaceStyle = .dark; view.backgroundColor = HiveTheme.ui(HiveTheme.bgHex)
        let title = UILabel(); title.text = "Scan QR Code"; Dashboard.label(title, 19, .semibold, HiveTheme.ui(HiveTheme.fgHex), lines: 1)
        let close = UIButton(type: .system); Dashboard.pill(close, "Cancel", primary: false, heightInset: 7); close.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.dismiss(animated: true) }, for: .touchUpInside)
        let header = UIStackView(arrangedSubviews: [title, UIView(), close]); header.alignment = .center
        let box = UIView(); box.layer.cornerRadius = 20; box.layer.borderWidth = 2.5; box.layer.borderColor = HiveTheme.ui(HiveTheme.accentHex).cgColor; box.isUserInteractionEnabled = false
        hint.text = "Point at the QR code in Settings → Devices."; Dashboard.label(hint, 13.5, .medium, HiveTheme.ui(HiveTheme.fgHex), center: true)
        let pasteFooter = UIButton(type: .system); Dashboard.pill(pasteFooter, "Paste Link", primary: false, heightInset: 10); pasteFooter.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.onPasteFallback() }, for: .touchUpInside)
        let footer = UIStackView(arrangedSubviews: [hint, pasteFooter]); footer.axis = .vertical; footer.alignment = .center; footer.spacing = 14
        Dashboard.label(fbMsg, 13.5, .regular, HiveTheme.ui(HiveTheme.mutedHex), center: true, lines: 3)
        let fbPaste = UIButton(type: .system); Dashboard.pill(fbPaste, "Paste Link", primary: true, heightInset: 11); fbPaste.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.onPasteFallback() }, for: .touchUpInside)
        var sc = UIButton.Configuration.plain(); sc.title = "Open Settings"; sc.baseForegroundColor = HiveTheme.ui(HiveTheme.accentHex); settingsBtn.configuration = sc
        settingsBtn.addAction(UIAction { _ in if let u = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(u) } }, for: .touchUpInside)
        let fbStack = UIStackView(arrangedSubviews: [fbMsg, fbPaste, settingsBtn]); fbStack.axis = .vertical; fbStack.alignment = .center; fbStack.spacing = 12
        Dashboard.card(fbCard, fbStack, radius: 18, padV: 22, padH: 20); fbCard.isHidden = true
        for v in [box, header, footer, fbCard] { v.translatesAutoresizingMaskIntoConstraints = false; view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([header.topAnchor.constraint(equalTo: g.topAnchor, constant: 12), header.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 20), header.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -20),
            box.centerXAnchor.constraint(equalTo: view.centerXAnchor), box.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: -20), box.widthAnchor.constraint(equalToConstant: 240), box.heightAnchor.constraint(equalToConstant: 240),
            footer.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 24), footer.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -24), footer.bottomAnchor.constraint(equalTo: g.bottomAnchor, constant: -28),
            fbCard.centerXAnchor.constraint(equalTo: view.centerXAnchor), fbCard.centerYAnchor.constraint(equalTo: view.centerYAnchor), fbCard.widthAnchor.constraint(lessThanOrEqualToConstant: 320), fbCard.leadingAnchor.constraint(greaterThanOrEqualTo: g.leadingAnchor, constant: 24)])
        let fail = { (m: String, cfg: Bool) in box.isHidden = true; footer.isHidden = true; self.fbMsg.text = m; self.settingsBtn.isHidden = !cfg; self.fbCard.isHidden = false }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: startSession(onFail: fail)
        case .notDetermined: AVCaptureDevice.requestAccess(for: .video) { [weak self] ok in DispatchQueue.main.async { ok ? self?.startSession(onFail: fail) : fail("Camera access is off. Enable it in Settings or paste your link.", true) } }
        default: fail("Camera access is off. Enable it in Settings or paste your link.", true)
        }
    }
    override func viewDidLayoutSubviews() { super.viewDidLayoutSubviews(); preview?.frame = view.bounds }
    override func viewWillDisappear(_ animated: Bool) { super.viewWillDisappear(animated); stopSession() }
    private func startSession(onFail: (String, Bool) -> Void) {
        guard !configured else { queue.async { if !self.session.isRunning { self.session.startRunning() } }; return }
        guard let dev = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: dev), session.canAddInput(input) else { return onFail("Camera unavailable. Paste your pairing link instead.", false) }
        let out = AVCaptureMetadataOutput(); guard session.canAddOutput(out) else { return onFail("Camera unavailable. Paste your pairing link instead.", false) }
        session.beginConfiguration(); session.addInput(input); session.addOutput(out); out.setMetadataObjectsDelegate(self, queue: .main)
        if out.availableMetadataObjectTypes.contains(.qr) { out.metadataObjectTypes = [.qr] }; session.commitConfiguration(); configured = true
        let l = AVCaptureVideoPreviewLayer(session: session); l.videoGravity = .resizeAspectFill; l.frame = view.bounds; view.layer.insertSublayer(l, at: 0); preview = l
        queue.async { [weak self] in self?.session.startRunning() }
    }
    private func stopSession() { queue.async { [weak self] in guard let self, self.session.isRunning else { return }; self.session.stopRunning() } }
    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
        guard !handled else { return }
        for obj in metadataObjects {
            guard let code = obj as? AVMetadataMachineReadableCodeObject, code.type == .qr, let raw = code.stringValue?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { continue }
            if let t = Pairing.parseTicket(raw), (raw.lowercased().hasPrefix("hive://") || !t.code.isEmpty || Link.shared.hasPreservedToken) { handled = true; UINotificationFeedbackGenerator().notificationOccurred(.success); stopSession(); onScanned(raw); return }
            hint.text = "Not a Hive pairing QR code."; hint.textColor = HiveTheme.ui(HiveTheme.alertHex)
        }
    }
}

#if !HIVE_APPSTORE
/// Keeps Hive alive in the background while Phone Control is active (`Link.shared.calls != nil`)
/// or while the user switches to Settings → Developer Mode to tap Hive for pairing.
final class BackgroundKeepAlive {
    static let shared = BackgroundKeepAlive()
    private let engine = AVAudioEngine()
    private var node: AVAudioSourceNode?
    private var observersAdded = false
    private(set) var active = false
    private(set) var running = false

    func setActive(_ on: Bool) {
        let apply = {
            self.installObserversIfNeeded()
            let shouldRun = on && !WakeWordListener.shared.active
            self.active = shouldRun
            if !shouldRun {
                guard self.running else { return }
                self.running = false
                if self.engine.isRunning { self.engine.stop() }
                if let n = self.node { self.engine.detach(n); self.node = nil }
                return
            }
            guard !self.running else { return }
            self.startSilentEngine()
        }
        if Thread.isMainThread { apply() } else { DispatchQueue.main.async(execute: apply) }
    }

    private func installObserversIfNeeded() {
        guard !observersAdded else { return }
        observersAdded = true
        NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
            guard let self, self.active, !WakeWordListener.shared.active,
                  let raw = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  AVAudioSession.InterruptionType(rawValue: raw) == .ended else { return }
            self.running = false
            self.startSilentEngine()
        }
    }

    private func startSilentEngine() {
        do {
            let s = AVAudioSession.sharedInstance()
            try s.setCategory(.playback, mode: .default, options: [.mixWithOthers])
            try s.setActive(true)
            if let old = self.node { self.engine.detach(old); self.node = nil }
            let src = AVAudioSourceNode { _, _, _, audioBufferList -> OSStatus in
                let abl = UnsafeMutableAudioBufferListPointer(audioBufferList)
                for b in abl { if let p = b.mData { memset(p, 0, Int(b.mDataByteSize)) } }
                return noErr
            }
            self.node = src
            self.engine.attach(src)
            self.engine.connect(src, to: self.engine.mainMixerNode, format: nil)
            self.engine.mainMixerNode.outputVolume = 0
            try self.engine.start()
            self.running = true
        } catch {
            self.running = false
        }
    }
}
#endif
