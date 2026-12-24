// Upgrade-resilient Hive pairing storage (Keychain + UserDefaults + Documents),
// legacy iroh:/loopback auto-migration, Managed App Config sync, and 410/edge_url discovery.
import Foundation
import Security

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
