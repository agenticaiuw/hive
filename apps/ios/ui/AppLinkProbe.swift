import Foundation

extension Link {
    func probeServerNow() {
        probeWork?.cancel(); probeWork = nil; guard let p = pairing, let base = p.baseURL else { return }
        probeGen += 1; let gen = probeGen, session = ensureHTTPSession()
        Task { [weak self] in
            guard let self else { return }
            let (st, http, data) = await self.authedCall(session: session, base: base, token: p.token, method: "GET", path: "api/me", body: nil)
            await MainActor.run {
                guard self.probeGen == gen, self.pairing == p else { return }
                let obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
                if let http { self.observeHTTPResponse(http, data: data) }
                guard self.pairing == p else { return }
                if st == 200 {
                    self.httpConnected = true; self.hostOffline = false; self.refused = false; self.failing = false
                    if self.pairNote.hasPrefix("Waiting for") { self.pairNote = "" }; self.changed()
                    if self.infoCheckedFor != p.url {
                        self.infoCheckedFor = p.url
                        Task { [weak self] in guard let self else { return }; let (_, ih, id) = await self.authedCall(session: session, base: base, token: p.token, method: "GET", path: "api/server/info", body: nil); await MainActor.run { if self.probeGen == gen, self.pairing == p, let ih { self.observeHTTPResponse(ih, data: id) } } }
                    }
                } else if st == 410 {
                    Task { [weak self] in guard let self else { return }; let (_, mh, md) = await self.authedCall(session: session, base: base, token: p.token, method: "POST", path: "api/node/hello", body: Data("{}".utf8)); await MainActor.run { if self.probeGen == gen, self.pairing == p, let mh { self.observeHTTPResponse(mh, data: md) } } }
                } else if st == 503 && (obj["host_offline"] as? Bool == true || obj["edge_online"] as? Bool == true) {
                    self.httpConnected = false; self.hostOffline = true; self.refused = false; self.changed(); self.scheduleProbe(after: 3)
                } else if st == 401 || st == 403 { self.httpConnected = false; self.hostOffline = false; self.refused = true; self.changed() }
                else if st == 0 || st >= 500 { if !self.wsConnected { self.httpConnected = false; self.changed() }; self.scheduleProbe(after: 5) }
            }
        }
    }

    private func scheduleProbe(after s: Int) { probeWork?.cancel(); let w = DispatchWorkItem { [weak self] in self?.probeServerNow() }; probeWork = w; DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(s), execute: w) }

    func authedCall(session: URLSession, base: URL, token: String, method: String, path: String, body: Data?) async -> (Int, HTTPURLResponse?, Data?) {
        func once(bearer: Bool) async -> (Int, HTTPURLResponse?, Data?) {
            var r = URLRequest(url: base.appendingPathComponent(path)); r.httpMethod = method
            if bearer { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
            if let body { r.setValue("application/json", forHTTPHeaderField: "Content-Type"); r.httpBody = body }
            do { let (d, res) = try await session.data(for: r); let h = res as? HTTPURLResponse; return (h?.statusCode ?? 0, h, d) } catch { return (0, nil, nil) }
        }
        let first = await once(bearer: true); guard first.0 == 401 || first.0 == 403 else { return first }
        var login = URLRequest(url: base.appendingPathComponent("api/login")); login.httpMethod = "POST"; login.setValue("application/json", forHTTPHeaderField: "Content-Type")
        login.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization"); login.httpBody = safeJSONData(["token": token])
        guard let (ld, lres) = try? await session.data(for: login), let lh = lres as? HTTPURLResponse else { return first }
        if lh.statusCode == 410 { return (410, lh, ld) }
        guard lh.statusCode == 200 else { return (lh.statusCode, lh, ld) }
        return await once(bearer: false)
    }

    func observeHTTPResponse(_ http: HTTPURLResponse, data: Data?) {
        guard let p = pairing else { return }
        let obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
        if let next = Pairing.canonicalURL(fromStatus: http.statusCode, headers: http.allHeaderFields, body: obj, currentURL: p.url) { migrateToCanonicalURL(next, preserving: p) }
        else if p.url.lowercased().hasPrefix("https://"), !Pairing.isLoopbackURL(p.url) { PairingStore.shared.recordEdgeURL(p.url) }
    }

    func applyCanonicalURLHint(movedTo: String?, edgeURL: String?) {
        guard let p = pairing else { return }
        var body: [String: Any] = [:]; if let movedTo, !movedTo.isEmpty { body["moved_to"] = movedTo }; if let edgeURL, !edgeURL.isEmpty { body["edge_url"] = edgeURL }
        if let next = Pairing.canonicalURL(fromStatus: (movedTo?.isEmpty == false) ? 410 : 200, headers: [:], body: body, currentURL: p.url) { migrateToCanonicalURL(next, preserving: p) }
    }

    private func migrateToCanonicalURL(_ next: String, preserving p: Pairing) {
        guard next != p.url, Pairing.isUsableURL(next) else { return }
        let upgraded = Pairing(url: next, token: p.token); upgraded.save(); pairNote = "Updated server to \(upgraded.label)."; adopt(upgraded)
    }

    func sendVoiceRequest(_ text: String) async -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "Say a command for Hive." }
        guard let p = pairing ?? Pairing.load() else { return "Connect Hive on this iPhone first." }
        guard let base = p.baseURL else { return "Couldn't reach your Hive Server." }
        let payload = safeJSONData(["text": trimmed, "node": "phone:iphone", "client_msg_id": UUID().uuidString])
        let session = await MainActor.run { self.ensureHTTPSession() }
        let (st, http, data) = await authedCall(session: session, base: base, token: p.token, method: "POST", path: "api/requests", body: payload)
        if let http { await MainActor.run { self.observeHTTPResponse(http, data: data) } }
        if st == 200 { return "Sent to Hive." }
        if st == 410, let m = await MainActor.run(body: { self.pairing }), m.url != p.url, let nb = m.baseURL {
            let (st2, _, _) = await authedCall(session: session, base: nb, token: m.token, method: "POST", path: "api/requests", body: payload)
            return st2 == 200 ? "Sent to Hive." : "Hive Server refused that request."
        }
        return st == 0 ? "Couldn't reach your Hive Server." : "Hive Server refused that request."
    }
}
