import Foundation
import Network
import Tailscale

/// Tailscale inside Hive (tailscale/libtailscale, built by build.sh), for a Hive Server at home on the owner's tailnet:
/// the app finds it there (TailnetPairing) and reaches it through its node's local SOCKS5 proxy, so the iPhone needs
/// neither the Tailscale app nor a VPN. The node is hive-phone on the tailnet; its keys stay in the app's container, so
/// the owner signs it in once.
final class Tailnet {
    static let shared = Tailnet()
    var hostname = "hive-phone"
    static let changed = Notification.Name("hive.changed")

    /// tailscale's backend state: NeedsLogin, Starting, Running, ...
    private(set) var state = ""
    private(set) var loginURL: URL?
    private(set) var proxy: ProxyConfiguration?
    /// The node's last status (ipnstate.Status, as LocalAPI's /localapi/v0/status serves it), with its peers.
    private(set) var status: [String: Any] = [:]
    private var sd: Int32 = -1
    private var polling = false

    var running: Bool { proxy != nil }

    func start() {
        guard sd < 0 else { return }
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("tailscale")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let s = tailscale_new()
        tailscale_set_dir(s, dir.path)
        tailscale_set_hostname(s, hostname)
        tailscale_set_logfd(s, -1)
        guard tailscale_start(s) == 0 else { update("Tailscale didn't start: \(Tailnet.error(s))", nil, nil); return }
        sd = s
        // Up returns once the node is signed in and running; until then the status carries the sign-in link.
        DispatchQueue.global().async { _ = tailscale_up(s) }
        Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.poll() }
        poll()
    }

    func pollNow() { poll() }

    private func poll() {
        guard sd >= 0, !polling else { return }
        polling = true
        let s = sd, needProxy = proxy == nil
        DispatchQueue.global().async {
            var out: UnsafeMutablePointer<CChar>?
            var st: [String: Any] = [:]
            if tailscale_status_json(s, &out) == 0, let out {
                st = (try? JSONSerialization.jsonObject(with: Data(bytes: out, count: strlen(out)))) as? [String: Any] ?? [:]
                free(out)
            }
            let state = st["BackendState"] as? String ?? ""
            let login = (st["AuthURL"] as? String).flatMap { $0.isEmpty ? nil : URL(string: $0) }
            let proxy = state == "Running" && needProxy ? Tailnet.loopback(s) : nil
            DispatchQueue.main.async {
                self.polling = false
                self.status = st
                self.update(state, state == "Running" ? nil : login, proxy)
            }
        }
    }

    private func update(_ state: String, _ login: URL?, _ proxy: ProxyConfiguration?) {
        let before = (self.state, loginURL, running)
        self.state = state
        loginURL = login
        if let proxy { self.proxy = proxy }
        if before != (self.state, loginURL, running) { NotificationCenter.default.post(name: Tailnet.changed, object: nil) }
    }

    private static func isHiveServerCandidate(_ name: String) -> Bool {
        name.hasPrefix("hive") && !name.hasPrefix("hive-app") && !name.hasPrefix("hive-phone") && !name.hasPrefix("hive-browser")
    }

    /// Sort exact `hive` / `hive-<digits>` servers ahead of arbitrary `hive-*` desktop peers.
    private static func candidateRank(_ name: String) -> (Int, String) {
        if name == "hive" { return (0, name) }
        if name.hasPrefix("hive-"), !name.dropFirst(5).isEmpty, name.dropFirst(5).allSatisfy(\.isNumber) { return (1, name) }
        if name == "hive-server" || name.hasPrefix("hive-server-") { return (2, name) }
        return (3, name)
    }

    private static func peerHosts(_ p: [String: Any], magicDNS: Bool) -> [String] {
        var out: [String] = []
        if magicDNS, var dns = p["DNSName"] as? String {
            if dns.hasSuffix(".") { dns.removeLast() }
            if !dns.isEmpty { out.append(dns) }
        }
        if let ips = p["TailscaleIPs"] as? [String] {
            for ip in ips where !ip.isEmpty && !ip.contains(":") && !out.contains(ip) { out.append(ip) }
        }
        return out
    }

    /// The peers that may be the owner's Hive Server, as hosts to try: online, named hive-something (as Hive Server names
    /// its node), and not one of Hive's own client nodes (app, phone, browser).
    static func hives(in status: [String: Any], savedHost: String? = nil) -> [String] {
        // A saved server may temporarily be offline. Keep its selection across reconnects.
        if let savedHost { return [savedHost] }
        let magicDNS = (status["CurrentTailnet"] as? [String: Any])?["MagicDNSEnabled"] as? Bool ?? true
        let peers = (status["Peer"] as? [String: Any] ?? [:]).values.compactMap { $0 as? [String: Any] }
        return peers.compactMap { p -> ((Int, String), String)? in
            let name = (p["HostName"] as? String ?? "").lowercased()
            guard p["Online"] as? Bool == true, isHiveServerCandidate(name),
                  let host = peerHosts(p, magicDNS: magicDNS).first else { return nil }
            return (candidateRank(name), host)
        }.sorted { $0.0 < $1.0 }.map { $0.1 }
    }

    /// Candidate host lists (DNSName + Tailscale IPv4 fallback) per online Hive peer, so discovery works even when
    /// MagicDNS is disabled or DNS resolution over SOCKS5 fails.
    static func hiveTargets(in status: [String: Any], savedHost: String? = nil) -> [[String]] {
        if let savedHost { return [[savedHost]] }
        let magicDNS = (status["CurrentTailnet"] as? [String: Any])?["MagicDNSEnabled"] as? Bool ?? true
        let peers = (status["Peer"] as? [String: Any] ?? [:]).values.compactMap { $0 as? [String: Any] }
        return peers.compactMap { p -> ((Int, String), [String])? in
            let name = (p["HostName"] as? String ?? "").lowercased()
            guard p["Online"] as? Bool == true, isHiveServerCandidate(name) else { return nil }
            let hosts = peerHosts(p, magicDNS: magicDNS)
            return hosts.isEmpty ? nil : (candidateRank(name), hosts)
        }.sorted { $0.0 < $1.0 }.map { $0.1 }
    }

    /// Offline Hive Server peer names on the tailnet, so the UI can explain when the server is simply turned off.
    static func offlineHives(in status: [String: Any]) -> [String] {
        let peers = (status["Peer"] as? [String: Any] ?? [:]).values.compactMap { $0 as? [String: Any] }
        return peers.compactMap { p -> ((Int, String), String)? in
            let raw = p["HostName"] as? String ?? ""
            let name = raw.lowercased()
            guard p["Online"] as? Bool != true, isHiveServerCandidate(name) else { return nil }
            return (candidateRank(name), raw)
        }.sorted { $0.0 < $1.0 }.map { $0.1 }
    }

    /// The node's SOCKS5 proxy onto the tailnet (user "tsnet", a random password), as URLSession and WebKit take it.
    private static func loopback(_ s: Int32) -> ProxyConfiguration? {
        var addr = [CChar](repeating: 0, count: 64), cred = [CChar](repeating: 0, count: 33), api = [CChar](repeating: 0, count: 33)
        guard tailscale_loopback(s, &addr, addr.count, &cred, &api) == 0 else { return nil }
        let a = String(cString: addr)
        guard let colon = a.lastIndex(of: ":"), let port = UInt16(a[a.index(after: colon)...]), let p = NWEndpoint.Port(rawValue: port) else { return nil }
        let host = String(a[..<colon]).trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        let proxy = ProxyConfiguration(socksv5Proxy: .hostPort(host: NWEndpoint.Host(host), port: p))
        proxy.applyCredential(username: "tsnet", password: String(cString: cred))
        return proxy
    }

    private static func error(_ s: Int32) -> String {
        var buf = [CChar](repeating: 0, count: 256)
        return tailscale_errmsg(s, &buf, buf.count) == 0 ? String(cString: buf) : "unknown error"
    }
}
