import Foundation

struct DurableOutboxEntry: Codable, Identifiable, Equatable, Sendable {
    var clientMsgId: String; var draftKey: String; var taskId: Int?; var projectSlug: String
    var text: String; var attachmentPaths: [String]; var createdAt: Int64; var attempts: Int
    var folder: String? = nil; var rawDraft: String? = nil; var forceNewSession: Bool? = nil; var queue: Bool? = nil
    var id: String { clientMsgId }
}

/// Per-scope serial send queues keyed by draftKey/session so one slow upload never blocks other projects.
@MainActor
final class SendQueuePool {
    private var tails: [String: Task<Void, Never>] = [:]
    private var activeCounts: [String: Int] = [:]
    var inFlightCount: Int { activeCounts.values.reduce(0, +) }
    var hasInFlight: Bool { inFlightCount > 0 }
    func inFlightCount(for scope: String) -> Int { activeCounts[Self.normalizeScope(scope)] ?? 0 }

    nonisolated static func normalizeScope(_ raw: String) -> String {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return s.isEmpty ? "default" : s
    }

    @discardableResult
    func enqueue<T: Sendable>(scope: String, operation: @escaping @MainActor () async -> T) -> Task<T, Never> {
        let key = Self.normalizeScope(scope), prev = tails[key]
        activeCounts[key, default: 0] += 1
        let work = Task<T, Never> { @MainActor in
            await prev?.value
            defer { let left = (self.activeCounts[key] ?? 1) - 1; if left <= 0 { self.activeCounts.removeValue(forKey: key) } else { self.activeCounts[key] = left } }
            return await operation()
        }
        let sentinel = Task<Void, Never> { @MainActor in _ = await work.value }
        tails[key] = sentinel
        Task { @MainActor in await sentinel.value; if self.tails[key] == sentinel { self.tails.removeValue(forKey: key) } }
        return work
    }
}

/// Crash- and restart-safe outbox persisting unsent Mac prompts and attachments atomically to ~/.config/hive/mac-outbox.json.
@MainActor
final class DurableOutboxStore {
    static let shared = DurableOutboxStore()
    nonisolated static var defaultFileURL: URL { URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/mac-outbox.json") }

    let fileURL: URL
    let queues = SendQueuePool()
    private var entries: [DurableOutboxEntry] = [], inFlightIds: Set<String> = [], inFlightByDraftKey: [String: String] = [:]
    private var draftSnapshots: [String: (draftKey: String, raw: String, files: [URL])] = [:], draining = false

    init(fileURL: URL = defaultFileURL) { self.fileURL = fileURL; reloadFromDisk() }

    var hasPending: Bool { !entries.isEmpty }
    var hasInFlight: Bool { !inFlightIds.isEmpty || queues.hasInFlight }
    var inFlightSendCount: Int { max(inFlightIds.count, queues.inFlightCount) }
    func isInFlight(_ clientMsgId: String) -> Bool { inFlightIds.contains(clientMsgId) }
    func activeClientMsgId(forDraftKey key: String) -> String? { inFlightByDraftKey[key] }
    func hasInFlightDraft(forKey key: String) -> Bool { draftSnapshots.values.contains { $0.draftKey == key } }
    func loadPending() -> [DurableOutboxEntry] { entries }

    func reloadFromDisk() {
        guard let d = try? Data(contentsOf: fileURL), let list = try? JSONDecoder().decode([DurableOutboxEntry].self, from: d) else { return }
        entries = list
    }

    @discardableResult
    func enqueue(_ entry: DurableOutboxEntry) -> DurableOutboxEntry {
        if let idx = entries.firstIndex(where: { $0.clientMsgId == entry.clientMsgId }) { entries[idx] = entry; persist(); return entry }
        if let dup = entries.firstIndex(where: { !inFlightIds.contains($0.clientMsgId) && $0.draftKey == entry.draftKey && $0.taskId == entry.taskId && $0.text == entry.text && $0.attachmentPaths == entry.attachmentPaths }) {
            persist(); return entries[dup]
        }
        entries.append(entry); persist(); return entry
    }

    func markInFlight(_ clientMsgId: String, draftKey: String = "", raw: String = "", files: [URL] = []) {
        inFlightIds.insert(clientMsgId)
        guard !draftKey.isEmpty else { return }
        inFlightByDraftKey[draftKey] = clientMsgId
        if !raw.isEmpty || !files.isEmpty { draftSnapshots[clientMsgId] = (draftKey, raw, files) }
    }

    func endInFlight(_ clientMsgId: String, keepPersistedOutbox: Bool) {
        inFlightIds.remove(clientMsgId)
        if let snap = draftSnapshots.removeValue(forKey: clientMsgId), inFlightByDraftKey[snap.draftKey] == clientMsgId { inFlightByDraftKey.removeValue(forKey: snap.draftKey) }
        inFlightByDraftKey = inFlightByDraftKey.filter { $0.value != clientMsgId }
        if !keepPersistedOutbox { entries.removeAll { $0.clientMsgId == clientMsgId } }
        persist()
    }

    func markDelivered(clientMsgId: String) { endInFlight(clientMsgId, keepPersistedOutbox: false) }
    func recordAttempt(clientMsgId: String) { guard let i = entries.firstIndex(where: { $0.clientMsgId == clientMsgId }) else { return }; entries[i].attempts += 1; persist() }

    func persist() {
        do {
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            let enc = JSONEncoder(); enc.outputFormatting = [.sortedKeys]
            try enc.encode(entries).write(to: fileURL, options: .atomic)
        } catch {}
    }

    func stashedDrafts() -> [String: String] {
        var out: [String: String] = [:]
        for s in draftSnapshots.values where !s.raw.isEmpty { let cur = out[s.draftKey] ?? ""; out[s.draftKey] = cur.isEmpty ? s.raw : Composer.mergeRestoredDraft(cur, current: s.raw) }
        return out
    }

    func stashedFiles() -> [String: [URL]] {
        var out: [String: [URL]] = [:]
        for s in draftSnapshots.values where !s.files.isEmpty { var list = out[s.draftKey] ?? []; for u in s.files where !list.contains(u) { list.append(u) }; out[s.draftKey] = list }
        return out
    }

    func beginDrain() -> Bool { guard !draining else { return false }; draining = true; return true }
    func endDrain() { draining = false }
}

private struct OutboxFileBody: Encodable { let data: String }
private struct OutboxFileResp: Decodable { let path: String? }
private struct OutboxMsgBody: Encodable { let text: String; let client_msg_id: String; let queue: Bool? }
private struct OutboxReqBody: Encodable { let text: String; let node: String; let client_msg_id: String }
private struct OutboxSessBody: Encodable { let prompt, folder, project, provider, model, effort, node, client_msg_id: String; let edit_on_device, workspace_transferred: Bool; let nodes: [String] }

@MainActor
extension IdeStore {
    nonisolated static func shouldRetryTransientHTTPStatus(_ code: Int) -> Bool { code == 429 || code == 502 || code == 503 || code == 504 }
    var inFlightSendCount: Int { max(DurableOutboxStore.shared.inFlightSendCount, pendingMessages.filter { !$0.sent }.count) }
    var hasInFlightSends: Bool { DurableOutboxStore.shared.hasInFlight || pendingMessages.contains { !$0.sent } }

    @discardableResult
    func waitForInFlightSends(maxWaitSeconds: TimeInterval = 4.0) async -> Bool {
        let deadline = Date().addingTimeInterval(max(0, maxWaitSeconds))
        while hasInFlightSends && Date() < deadline { try? await Task.sleep(for: .milliseconds(100)) }
        DurableOutboxStore.shared.persist()
        return !hasInFlightSends
    }

    func drainDurableOutbox(maxAttempts: Int = 12) async {
        let store = DurableOutboxStore.shared
        guard syncSelection, store.hasPending, store.beginDrain() else { return }
        defer { store.endDrain() }
        for entry in store.loadPending() where !store.isInFlight(entry.clientMsgId) {
            if entry.attempts >= maxAttempts {
                let live = entry.attachmentPaths.filter { FileManager.default.fileExists(atPath: $0) }.map { URL(fileURLWithPath: $0) }
                store.markDelivered(clientMsgId: entry.clientMsgId); restoreFailedDraft(entry.rawDraft ?? entry.text, forKey: entry.draftKey); restoreFailedFiles(live, forKey: entry.draftKey)
                flash("Couldn’t send a saved message — restored to draft"); continue
            }
            let res = await store.queues.enqueue(scope: entry.draftKey) { [weak self] in await self?.deliverOutboxEntry(entry) ?? 1 }.value
            if res == 0 {
                store.markDelivered(clientMsgId: entry.clientMsgId)
                let cur = uiDrafts[entry.draftKey] ?? ""; if cur.isEmpty || cur == entry.rawDraft || cur == entry.text { clearDraftNow(entry.draftKey) }
                let sent = Set(entry.attachmentPaths); if !sent.isEmpty, var curFiles = draftFiles[entry.draftKey] { curFiles.removeAll { sent.contains($0.path) }; setDraftFiles(curFiles, forKey: entry.draftKey) }
                flash("Sent saved message"); refreshState(); refreshChat(forceFollowUp: true)
            } else if res == 2 {
                let live = entry.attachmentPaths.filter { FileManager.default.fileExists(atPath: $0) }.map { URL(fileURLWithPath: $0) }
                store.markDelivered(clientMsgId: entry.clientMsgId); restoreFailedDraft(entry.rawDraft ?? entry.text, forKey: entry.draftKey); restoreFailedFiles(live, forKey: entry.draftKey)
                flash("Couldn’t send a saved message — restored to draft")
            }
        }
    }
    /// Returns 0 = delivered, 1 = transient failure (keep persisted for reconnect drain), 2 = permanent failure (restore to draft).
    private func deliverOutboxEntry(_ entry: DurableOutboxEntry) async -> Int {
        let store = DurableOutboxStore.shared
        store.recordAttempt(clientMsgId: entry.clientMsgId); store.markInFlight(entry.clientMsgId, draftKey: entry.draftKey)
        defer { store.endInFlight(entry.clientMsgId, keepPersistedOutbox: true) }
        var parts = entry.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? [] : [entry.text]
        for path in entry.attachmentPaths where FileManager.default.fileExists(atPath: path) {
            let url = URL(fileURLWithPath: path)
            guard let enc = await Task.detached(priority: .userInitiated, operation: { () -> String? in guard let sz = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, sz <= 25 * 1024 * 1024, let d = try? Data(contentsOf: url) else { return nil }; return d.base64EncodedString() }).value else { return 2 }
            let name = url.lastPathComponent.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "attachment"
            let up = await postOutbox("/api/files?node=mac&name=\(name)", body: OutboxFileBody(data: enc), timeout: 60)
            guard up.ok, let d = up.data, let p = (try? JSONDecoder().decode(OutboxFileResp.self, from: d))?.path, !p.isEmpty else { return up.transient ? 1 : 2 }
            parts.append("Attachment: \(p)")
        }
        let text = parts.joined(separator: "\n\n"); guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return 0 }
        let res: (ok: Bool, transient: Bool, data: Data?)
        if let tid = entry.taskId, tid > 0 { res = await postOutbox("/api/tasks/\(tid)/message", body: OutboxMsgBody(text: text, client_msg_id: entry.clientMsgId, queue: entry.queue == true ? true : nil), timeout: 30) }
        else if entry.forceNewSession == true || !(entry.folder ?? "").isEmpty || !entry.projectSlug.isEmpty {
            let folder = entry.folder ?? "", onMac = vmConnected && !folder.isEmpty && transferredWorkspaces[folder] == nil
            res = await postOutbox("/api/sessions", body: OutboxSessBody(prompt: text, folder: transferredWorkspaces[folder] ?? folder, project: entry.projectSlug, provider: provider, model: model, effort: effort == "default" ? "" : effort, node: "mac", client_msg_id: entry.clientMsgId, edit_on_device: onMac, workspace_transferred: transferredWorkspaces[folder] != nil, nodes: onMac ? ["vm", "mac"] : ["vm"]), timeout: 30)
        } else { res = await postOutbox("/api/requests", body: OutboxReqBody(text: text, node: "mac", client_msg_id: entry.clientMsgId), timeout: 30) }
        return res.ok ? 0 : (res.transient ? 1 : 2)
    }
    private func postOutbox<T: Encodable>(_ path: String, body: T, timeout: TimeInterval) async -> (ok: Bool, transient: Bool, data: Data?) {
        guard var req = request("POST", path, timeout: timeout) else { return (false, true, nil) }
        guard let encoded = try? JSONEncoder().encode(body) else { return (false, false, nil) }
        req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = encoded
        let delays: [UInt64] = [400_000_000, 1_200_000_000, 2_500_000_000]
        for i in 0...delays.count {
            do {
                let (data, resp) = try await URLSession.shared.data(for: req); let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
                if code == 200 { return (true, false, data) }
                let tr = Self.shouldRetryTransientHTTPStatus(code) || code == 0
                if i < delays.count && tr { try? await Task.sleep(nanoseconds: delays[i]); continue }
                return (false, tr, nil)
            } catch {
                let tr = [NSURLErrorCannotConnectToHost, NSURLErrorTimedOut, NSURLErrorNetworkConnectionLost, NSURLErrorNotConnectedToInternet, NSURLErrorCannotFindHost].contains((error as NSError).code)
                if i < delays.count && tr { try? await Task.sleep(nanoseconds: delays[i]); continue }
                return (false, tr, nil)
            }
        }
        return (false, true, nil)
    }
}
