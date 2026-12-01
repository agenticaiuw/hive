import Foundation

/// The pairing Hive holds, in Documents/phone-relay.json: the server's phone WebSocket and the phone's key. Hive gets it
/// from the Hive Server over Tailscale (TailnetPairing).
struct Pairing: Equatable {
    static var saved: URL { URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Documents/phone-relay.json") }

    let url: URL
    let token: String
    var host: String { url.host ?? "" }
    /// On the owner's tailnet: its MagicDNS name, or its tailnet address (100.64.0.0/10) when MagicDNS is off.
    var tailnet: Bool {
        let h = host.lowercased(), p = h.split(separator: ".").compactMap { Int($0) }
        return h.hasSuffix(".ts.net") || (p.count == 4 && p[0] == 100 && (64..<128).contains(p[1]))
    }
    /// The dashboard of the same Hive: the WebSocket's web twin (http), without /phone/device. The server signs the
    /// owner's own devices in by themselves.
    var dashboard: URL {
        var c = URLComponents(url: url, resolvingAgainstBaseURL: false)!
        c.scheme = "http"
        c.path = String(c.path.dropLast("phone/device".count))
        c.query = nil
        return c.url!
    }

    static func checked(_ json: Any?) -> Pairing? {
        guard let d = json as? [String: Any], let endpoint = d["url"] as? String, let token = d["token"] as? String,
              (40...512).contains(token.count), let url = URL(string: endpoint), url.scheme == "ws",
              !(url.host ?? "").isEmpty, url.path.hasSuffix("/device") else { return nil }
        let p = Pairing(url: url, token: token)
        // Plain ws, only inside the owner's tailnet, which WireGuard encrypts.
        return p.tailnet ? p : nil
    }

    static func load() -> Pairing? {
        (try? Data(contentsOf: saved)).flatMap { checked(try? JSONSerialization.jsonObject(with: $0)) }
    }

    func save() {
        let json = try? JSONSerialization.data(withJSONObject: ["url": url.absoluteString, "token": token])
        try? json?.write(to: Pairing.saved, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
}

/// Pairing for the owner's own devices: once this app's node is signed in to Tailscale, it finds the Hive Server among its
/// peers (Tailnet.hives, then GET /health) and asks it for the phone's pairing. The server gives it only to a device on the
/// same Tailscale account as itself.
final class TailnetPairing {
    private var busy = false, last = Date.distantPast
    /// Explains why discovery hasn't paired yet (no server on tailnet, offline server, or server error).
    private(set) var note = ""

    private func setNote(_ next: String) {
        guard note != next else { return }
        note = next
        NotificationCenter.default.post(name: Tailnet.changed, object: nil)
    }

    /// Tries every 10 seconds while it's asked to (or immediately when `force` is true), once the node runs.
    func look(savedHost: String?, force: Bool = false, _ found: @escaping (Pairing) -> Void) {
        guard !busy, Tailnet.shared.running, let proxy = Tailnet.shared.proxy, force || last.timeIntervalSinceNow < -10 else { return }
        let status = Tailnet.shared.status
        let targets = Tailnet.hiveTargets(in: status, savedHost: savedHost)
        guard !targets.isEmpty else {
            let offline = Tailnet.offlineHives(in: status)
            if let first = offline.first {
                setNote("Signed in to Tailscale. Your Hive Server (\(first)) is offline — start Hive Server and tap Reload.")
            } else if status["Peer"] != nil {
                setNote("Signed in to Tailscale, but no Hive Server is on this Tailscale account yet. Start Hive Server on your computer or cloud server using the same Tailscale account, then tap Reload.")
            }
            return
        }
        busy = true
        last = Date()
        let cfg = URLSessionConfiguration.ephemeral
        cfg.timeoutIntervalForRequest = 8
        cfg.proxyConfigurations = [proxy]
        let session = URLSession(configuration: cfg)
        Task {
            enum Outcome { case paired(Pairing), failed(String) }
            var pairing: Pairing?
            var failure: String?
            // Probe candidate peers concurrently so non-server `hive-*` nodes never stall discovery.
            await withTaskGroup(of: Outcome.self) { group in
                for hostList in targets {
                    group.addTask {
                        var lastErr = "no response"
                        for host in hostList {
                            guard let base = URL(string: "http://\(host)") else { continue }
                            do {
                                let (h, _) = try await session.data(from: base.appendingPathComponent("health"))
                                guard (try? JSONSerialization.jsonObject(with: h) as? [String: Any])?["ok"] as? Bool == true else {
                                    lastErr = "\(host) is not a Hive Server"
                                    continue
                                }
                            } catch {
                                lastErr = "\(host): \(error.localizedDescription)"
                                continue
                            }
                            var r = URLRequest(url: base.appendingPathComponent("api/phone/tailnet"))
                            r.httpMethod = "POST"
                            do {
                                let (b, res) = try await session.data(for: r)
                                let code = (res as? HTTPURLResponse)?.statusCode ?? 0
                                guard code == 200 else {
                                    let msg = (try? JSONSerialization.jsonObject(with: b) as? [String: Any])?["error"] as? String
                                    lastErr = "\(host) refused pairing (HTTP \(code)\(msg.map { ": \($0)" } ?? ""))"
                                    continue
                                }
                                let candidate = Pairing.checked(try? JSONSerialization.jsonObject(with: b))
                                if let savedHost, candidate?.host.caseInsensitiveCompare(savedHost) != .orderedSame {
                                    lastErr = "\(host) returned a different server address"
                                    continue
                                }
                                if let candidate { return .paired(candidate) }
                                lastErr = "\(host) returned an invalid pairing"
                            } catch {
                                lastErr = "\(host): \(error.localizedDescription)"
                            }
                        }
                        return .failed(lastErr)
                    }
                }
                for await outcome in group {
                    switch outcome {
                    case .paired(let p):
                        if pairing == nil {
                            pairing = p
                            group.cancelAll()
                        }
                    case .failed(let err):
                        if failure == nil { failure = err }
                    }
                }
            }
            session.invalidateAndCancel()
            let result = pairing
            let detail = failure
            await MainActor.run {
                self.busy = false
                if let result {
                    self.setNote("")
                    found(result)
                } else if let detail {
                    self.setNote("Signed in to Tailscale, but couldn't connect to Hive Server (\(detail)). Tap Reload to try again.")
                }
            }
        }
    }
}
