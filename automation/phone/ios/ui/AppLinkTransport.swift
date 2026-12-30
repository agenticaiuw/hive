import Foundation
import UIKit
import UserNotifications

extension Link {
    public func urlSession(_ s: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol p: String?) {
        DispatchQueue.main.async { [weak self] in
            guard let self, webSocketTask == self.socket else { return }
            self.wsConnected = true; self.wsRefused = false; self.wsPingPending = false; self.hostOffline = false; self.failing = false; self.retry = 0; self.refused = false; self.changed(); self.probeServerNow()
#if !HIVE_APPSTORE
            self.sendDeveloperIdentity()
#endif
        }
    }
    public func urlSession(_ s: URLSession, webSocketTask: URLSessionWebSocketTask, didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?) {
        DispatchQueue.main.async { [weak self] in self?.reconnect(webSocketTask) }
    }
    public func urlSession(_ s: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let ws = task as? URLSessionWebSocketTask else { return }
        DispatchQueue.main.async { [weak self] in self?.reconnect(ws) }
    }

#if !HIVE_APPSTORE
    @objc public func saveDeveloperIdentity(_ device: String) { UserDefaults.standard.set(device, forKey: "HiveIdentityToSend"); sendDeveloperIdentity() }
    @objc public func backupDeveloperPairing(_ data: Data, udid: String?) { PairingStore.shared.saveDeveloperPairing(data, udid: udid) }
    @objc public func restoreDeveloperPairingIfNeeded(toPath path: String) -> Bool {
        if FileManager.default.fileExists(atPath: path) {
            if let existing = try? Data(contentsOf: URL(fileURLWithPath: path)), !existing.isEmpty {
                PairingStore.shared.saveDeveloperPairing(existing, udid: nil)
            }
            return true
        }
        guard let saved = PairingStore.shared.loadDeveloperPairing() ?? PairingStore.shared.loadManagedDeveloperPairing() else { return false }
        let url = URL(fileURLWithPath: path)
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try saved.data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            if let udid = saved.udid { UserDefaults.standard.set(udid, forKey: "HiveIdentityToSend") }
            return true
        } catch {
            return false
        }
    }
    func syncKeepAlive() { BackgroundKeepAlive.shared.setActive((pairingKeepAliveRequested || calls != nil || (phoneControlKeepAliveActive && pairing != nil)) && !WakeWordListener.shared.active) }
    @objc public func setPairingKeepAlive(_ on: Bool) { pairingKeepAliveRequested = on; syncKeepAlive() }
    @objc public func appWillResignActive() { phoneControlKeepAliveActive = calls != nil && pairing != nil; syncKeepAlive() }
    @objc public func appDidEnterBackground() { phoneControlKeepAliveActive = calls != nil && pairing != nil; syncKeepAlive() }
    private func sendDeveloperIdentity() {
        guard connected, let dev = UserDefaults.standard.string(forKey: "HiveIdentityToSend"), let p = pairing, let base = activeBase,
              let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first, let id = try? Data(contentsOf: docs.appendingPathComponent("developer-pairing.plist")) else { return }
        var r = URLRequest(url: base.appendingPathComponent("phone/bootstrap/\(dev)")); r.httpMethod = "POST"; r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("application/x-plist", forHTTPHeaderField: "Content-Type"); r.httpBody = id
        ensureHTTPSession().dataTask(with: r) { _, res, _ in if let c = (res as? HTTPURLResponse)?.statusCode, c == 200 || c == 409 { UserDefaults.standard.removeObject(forKey: "HiveIdentityToSend") } }.resume()
    }
#endif

    func changed() { NotificationCenter.default.post(name: Link.changed, object: nil) }
    var summary: String {
        if !pairNote.isEmpty { return pairNote }
        if migrationReason != nil { return "Connection expired — pair again." }
        guard let p = pairing else { return "Not paired" }
        if refused { return "Session expired — pair again." }
        if hostOffline { return "Waiting for your computer…" }
        return connected ? p.label : "Connecting…"
    }

    static func reconnectDelay(retry: Int, pcActive: Bool, refused: Bool, httpConnected: Bool) -> Int {
        let r = max(retry, 0)
        if pcActive { return min(10, 1 << min(r, 3)) }
        if refused { return 60 }
        return httpConnected ? min(15, 1 << min(r, 4)) : min(15, 1 << min(r, 4))
    }

    func reconnect(_ ws: URLSessionWebSocketTask) {
        guard ws == socket else { return }; socket = nil; failing = true; wsConnected = false; wsPingPending = false
        let http = ws.response as? HTTPURLResponse, st = http?.statusCode ?? 0
        if let http { observeHTTPResponse(http, data: nil) }
        if st == 401 || st == 403 { wsRefused = true; if !httpConnected { refused = true } }
        probeServerNow(); ws.cancel(with: .goingAway, reason: nil); changed()
#if !HIVE_APPSTORE
        let pcActive = calls != nil
#else
        let pcActive = false
#endif
        let delay = Self.reconnectDelay(retry: retry, pcActive: pcActive, refused: refused, httpConnected: httpConnected); retry += 1
        reconnectWork?.cancel(); let work = DispatchWorkItem { [weak self] in guard let self, self.socket == nil, self.pairing != nil else { return }; self.reconnectWork = nil; self.connect() }
        reconnectWork = work; DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(delay), execute: work)
    }

    func receive(_ ws: URLSessionWebSocketTask) {
        ws.receive { [weak self] res in
            guard let self, ws == self.socket else { return }
            switch res {
            case .failure: DispatchQueue.main.async { self.reconnect(ws) }
            case .success(let msg):
                let data: Data? = switch msg { case .string(let s): s.data(using: .utf8); case .data(let d): d; @unknown default: nil }
                if let data, let cmd = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
                    if let ping = cmd["ping"], !(ping is NSNull) {
                        if let pong = safeJSONString(["pong": ping]) { ws.send(.string(pong)) { [weak self] err in if err != nil { DispatchQueue.main.async { self?.reconnect(ws) } } } }
                        DispatchQueue.main.async { guard ws == self.socket else { return }; self.refused = false; self.failing = false; self.wsConnected = true; self.retry = 0 }
                    } else if cmd["pong"] != nil {
                        DispatchQueue.main.async { guard ws == self.socket else { return }; self.refused = false; self.failing = false; self.wsConnected = true; self.retry = 0 }
                    } else {
                        DispatchQueue.main.async {
                            guard ws == self.socket else { return }; self.refused = false; self.failing = false
                            if cmd["moved_to"] != nil || cmd["edge_url"] != nil { self.applyCanonicalURLHint(movedTo: cmd["moved_to"] as? String, edgeURL: cmd["edge_url"] as? String) }
                            else if cmd.keys.contains("update") {
#if !HIVE_APPSTORE
                                self.update = (cmd["update"] as? String).flatMap(URL.init(string:)).flatMap { $0.scheme == "itms-services" ? $0 : nil }; self.changed()
#endif
                            } else { self.forward(cmd, ws) }
                        }
                    }
                }
                self.receive(ws)
            }
        }
    }

    private static let routes = try! NSRegularExpression(pattern: "^/(status|screenshot|session|wda)(/|\\?|$)")

    private func forward(_ cmd: [String: Any], _ ws: URLSessionWebSocketTask) {
        guard let path = cmd["path"] as? String, let method = cmd["method"] as? String, let id = cmd["id"] as? String, let body = cmd["body"] as? String,
              Link.routes.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)) != nil, !path.contains(".."), !path.contains("%"), !path.contains("\\"), ["GET", "POST", "DELETE"].contains(method) else { return }
#if HIVE_APPSTORE
        let off = ["value": ["error": "unsupported", "message": "Hive App Store Edition includes Dashboard, Safari Extension, and Voice Shortcuts. Full device screen control requires the power-user build."]]
        return reply(id, 501, safeJSONString(off) ?? "", ws)
#else
        guard let calls else {
            if autoStartPhoneControl && !phoneControlRequested { requestPhoneControl() }
            else if !phoneControlRequested && !phoneControlPrompted {
                phoneControlPrompted = true; control = "An agent requested Phone Control."
                changed()
                if UIApplication.shared.applicationState != .active {
                    let c = UNMutableNotificationContent(); c.title = "Hive Phone Control"; c.body = "An agent wants to automate your iPhone. Open Hive to allow."
                    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "hive.phone.control", content: c, trigger: nil))
                }
            }
            let msg = phoneControlRequested ? (control.isEmpty ? "Phone control is starting on iPhone." : control) : "Phone control is paused on iPhone. Tap Phone Control in Hive (or run the Start Phone Control Shortcut) to enable it."
            let off = ["value": ["error": "phone control is off", "message": msg]]
            return reply(id, 503, safeJSONString(off) ?? "", ws)
        }
        Link.performControl { [weak self] in calls(method, path, body) { [weak self] st, txt in self?.reply(id, st, txt, ws) } }
#endif
    }

    static func performControl(_ work: @escaping () -> Void) { CFRunLoopPerformBlock(CFRunLoopGetMain(), RunLoop.Mode.common.rawValue as CFString, work); CFRunLoopWakeUp(CFRunLoopGetMain()) }

    private func reply(_ id: String, _ st: Int, _ txt: String, _ ws: URLSessionWebSocketTask) {
        wsDispatchQueue.async { [weak self] in
            guard let self, ws == self.socket else { return }
            let (s, t) = txt.utf8.count > 12 << 20 ? (502, "{\"error\":\"response too large\"}") : (st, txt)
            // Stay strictly below Cloudflare Edge's WS_TEXT_INLINE_BYTES (350 KiB) to avoid 3x re-chunking.
            let chunkLimit = 256 * 1024, utf8 = Array(t.utf8)
            if utf8.count <= chunkLimit {
                guard let str = safeJSONString(["id": id, "status": s, "body": t]) else { return }
                ws.send(.string(str)) { [weak self] err in if err != nil { DispatchQueue.main.async { self?.reconnect(ws) } } }
                return
            }
            var chunks: [String] = [], pos = 0
            chunks.reserveCapacity((utf8.count + chunkLimit - 1) / chunkLimit)
            while pos < utf8.count {
                var end = min(pos + chunkLimit, utf8.count)
                if end < utf8.count { while end > pos && (utf8[end] & 0xC0) == 0x80 { end -= 1 }; if end == pos { end = min(pos + chunkLimit, utf8.count) } }
                chunks.append(String(decoding: utf8[pos..<end], as: UTF8.self)); pos = end
            }
            func sendNext(_ i: Int) {
                guard i < chunks.count, ws == self.socket else { return }
                guard let frame = safeJSONString(["id": id, "status": s, "chunk_idx": i, "chunk_total": chunks.count, "chunk": chunks[i]]) else { return }
                ws.send(.string(frame)) { [weak self] err in
                    guard let self else { return }
                    if err != nil { DispatchQueue.main.async { self.reconnect(ws) } } else { self.wsDispatchQueue.async { sendNext(i + 1) } }
                }
            }
            sendNext(0)
        }
    }
}
