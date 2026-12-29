import AppKit
import Foundation
import SwiftUI

// Draft persistence, alias-key clearing, and local-subagent/session hydration helpers.
@MainActor
extension IdeStore {
    nonisolated static func taskDetailDraftKey(for taskId: Int) -> String { "task:\(taskId)" }
    func draftKey(for taskId: Int) -> String {
        if let t = allTasks.first(where: { $0.id == taskId }) ?? (loadedTask?.id == taskId ? loadedTask : nil) {
            if t.agentRole == "external" && !t.agentName.isEmpty { return String("session:x:\(t.agentName)".prefix(96)) }
            if t.agentId > 0 { return "session:a:\(t.agentId)" }
        }
        return "chat:\(taskId)"
    }
    func draftAliasKeys(for key: String, taskId: Int? = nil) -> [String] {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return [] }
        if k.hasPrefix("task:") { return [k] }
        var out: [String] = []
        var seen = Set<String>()
        func add(_ s: String) {
            let clean = s.trimmingCharacters(in: .whitespacesAndNewlines)
            if !clean.isEmpty && seen.insert(clean).inserted { out.append(clean) }
        }
        add(k)
        var pool = allTasks
        if let lt = loadedTask, !pool.contains(where: { $0.id == lt.id }) { pool.append(lt) }
        var seedTaskIds: Set<Int> = []
        var seedAgentIds: Set<Int> = []
        var seedExtKeys: Set<String> = []
        if let tid = taskId, tid > 0 { seedTaskIds.insert(tid); add("chat:\(tid)") }
        if k.hasPrefix("chat:"), let tid = Int(k.dropFirst(5)), tid > 0 { seedTaskIds.insert(tid) }
        else if k.hasPrefix("session:a:"), let aid = Int(k.dropFirst(10)), aid > 0 { seedAgentIds.insert(aid) }
        else if k.hasPrefix("session:x:") { seedExtKeys.insert(k) }
        if taskId == nil, page == .chat, let sel = selectedChat, sel > 0, k == sessionDraftKey {
            seedTaskIds.insert(sel); add("chat:\(sel)")
        }
        for tid in seedTaskIds {
            if let t = pool.first(where: { $0.id == tid }) {
                if t.agentId > 0 { seedAgentIds.insert(t.agentId); add("session:a:\(t.agentId)") }
                if t.agentRole == "external" && !t.agentName.isEmpty {
                    let xk = String("session:x:\(t.agentName)".prefix(96))
                    seedExtKeys.insert(xk); add(xk)
                }
            }
        }
        if !seedAgentIds.isEmpty || !seedExtKeys.isEmpty {
            for t in pool {
                let xk = (t.agentRole == "external" && !t.agentName.isEmpty) ? String("session:x:\(t.agentName)".prefix(96)) : ""
                let matchesAgent = t.agentId > 0 && seedAgentIds.contains(t.agentId)
                let matchesExt = !xk.isEmpty && seedExtKeys.contains(xk)
                if matchesAgent || matchesExt {
                    add("chat:\(t.id)")
                    if t.agentId > 0 { add("session:a:\(t.agentId)") }
                    if !xk.isEmpty { add(xk) }
                }
            }
        }
        return out
    }
    static func inlineTokenSignature(_ s: String) -> String {
        guard s.unicodeScalars.contains(where: { $0.value >= 0xE000 && $0.value <= 0xE00B }) else { return "" }
        var out = ""
        ChatTextView.scanEncoded(s, onToken: { ch, raw in out.append(ch); out.append(raw); out.append("\u{1F}") }, onText: { _ in })
        return out
    }
    func notifyExternalDraftChange() {
        draftExternalSeq &+= 1
        draftSyncRev &+= 1
    }
    func clearDraftAlias(_ alias: String, ts: Int64, syncRemote: Bool, persistImmediately: Bool = false) {
        let a = alias.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !a.isEmpty else { return }
        draftSaveTasks[a]?.cancel()
        draftSaveTasks.removeValue(forKey: a)
        uiDrafts.removeValue(forKey: a)
        if ts > (uiDraftTimestamps[a] ?? 0) { uiDraftTimestamps[a] = ts }
        knownServerDraftKeys.remove(a)
        dirtyDraftKeys.remove(a)
        if persistImmediately {
            persistDraftsToDefaultsNow()
        } else {
            scheduleDraftDefaultsPersist()
        }
    }
    func pruneStaleDraftAliases() {
        guard !uiDrafts.isEmpty else { return }
        for (k, v) in uiDrafts where !v.isEmpty {
            let aliases = draftAliasKeys(for: k)
            guard aliases.count > 1 else { continue }
            let myTs = uiDraftTimestamps[k] ?? 0
            var newestOtherTs: Int64 = 0
            for ak in aliases where ak != k {
                let ats = uiDraftTimestamps[ak] ?? 0
                if ats > newestOtherTs { newestOtherTs = ats }
            }
            if newestOtherTs > myTs {
                let syncRemote = knownServerDraftKeys.contains(k) || k.hasPrefix("chat:")
                clearDraftAlias(k, ts: newestOtherTs, syncRemote: syncRemote, persistImmediately: false)
                if sessionDraftKey == k && !input.isEmpty { loadActiveDraft() }
            }
        }
    }
    /// Draft key for the main project/session composer (`s.input`), strictly isolated from task-detail overlays.
    var sessionDraftKey: String {
        if let id = selectedChat { return draftKey(for: id) }
        if !attachedPath.isEmpty { return "folder:\(attachedPath)" }
        return "chat:new"
    }
    var activeDraftKey: String {
        if let tid = activeTaskDraftId, tid > 0 { return Self.taskDetailDraftKey(for: tid) }
        return sessionDraftKey
    }
    func setActiveTaskDraft(_ taskId: Int?) {
        let next: Int? = (taskId ?? 0) > 0 ? taskId : nil
        if activeTaskDraftId != next { activeTaskDraftId = next }
    }
    func draftBinding(for key: String) -> Binding<String> {
        Binding(
            get: { self.draft(for: key) },
            set: { next in
                guard self.draft(for: key) != next else { return }
                self.saveDraftSilently(key, next)
            }
        )
    }
    func appendDictatedText(_ words: String, forKey key: String? = nil) {
        let targetKey = (key?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? activeDraftKey
        if !targetKey.hasPrefix("task:") && targetKey == sessionDraftKey {
            suppressingInputNotify = true
            VoiceEngine.append(words, to: &input)
            suppressingInputNotify = false
            notifyExternalDraftChange()
            return
        }
        var cur = draft(for: targetKey); VoiceEngine.append(words, to: &cur); saveDraftSilently(targetKey, cur)
        notifyExternalDraftChange()
    }
    func draft(for key: String) -> String { uiDrafts[key] ?? "" }
    func files(for key: String) -> [URL] { draftFiles[key] ?? [] }
    func mergedPersistedDrafts() -> [String: String] {
        var out = uiDrafts
        for (k, raw) in DurableOutboxStore.shared.stashedDrafts() where !raw.isEmpty {
            let cur = out[k] ?? ""
            out[k] = cur.isEmpty ? raw : (cur == raw ? raw : Composer.mergeRestoredDraft(raw, current: cur))
        }
        return out
    }
    func mergedPersistedDraftFiles() -> [String: [String]] {
        var out = draftFiles.mapValues { $0.map(\.path) }.filter { !$0.value.isEmpty }
        for (k, urls) in DurableOutboxStore.shared.stashedFiles() {
            var list = out[k] ?? []; for p in urls.map(\.path) where !list.contains(p) { list.insert(p, at: 0) }
            if !list.isEmpty { out[k] = list }
        }
        return out
    }
    func persistDraftsToDefaultsNow() {
        defaults.set(mergedPersistedDrafts(), forKey: "hive.ui_drafts"); defaults.set(uiDraftTimestamps, forKey: "hive.ui_drafts_ts")
    }
    func persistDraftFiles() { defaults.set(mergedPersistedDraftFiles(), forKey: "hive.ui_draft_files") }
    func setDraftFiles(_ urls: [URL], forKey key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        if urls.isEmpty { draftFiles.removeValue(forKey: k) } else { draftFiles[k] = urls }
        persistDraftFiles()
    }
    func addDraftFile(_ url: URL, forKey key: String? = nil) {
        let k = key ?? activeDraftKey; var list = draftFiles[k] ?? []
        if !list.contains(url) { list.append(url); setDraftFiles(list, forKey: k) }
    }
    func removeDraftFile(_ url: URL, forKey key: String? = nil) {
        let k = key ?? activeDraftKey; guard var list = draftFiles[k] else { return }
        list.removeAll { $0 == url }; setDraftFiles(list, forKey: k)
    }
    func restoreFailedFiles(_ batch: [URL], forKey key: String) {
        guard !batch.isEmpty else { return }
        var cur = draftFiles[key] ?? []; cur.insert(contentsOf: batch.filter { !cur.contains($0) }, at: 0); setDraftFiles(cur, forKey: key)
    }
    func filesBinding(for key: String) -> Binding<[URL]> {
        Binding(get: { self.draftFiles[key] ?? [] }, set: { self.setDraftFiles($0, forKey: key) })
    }
    var appVersionLabel: String {
        let v = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? ""
        let b = (Bundle.main.infoDictionary?["CFBundleVersion"] as? String) ?? ""
        if !v.isEmpty && !b.isEmpty && v != b { return "v\(v) (\(b))" }
        return !v.isEmpty ? "v\(v)" : (!b.isEmpty ? "build \(b)" : "local")
    }
    func loadActiveDraft() {
        let next = draft(for: sessionDraftKey)
        let changed = (input != next)
        suppressingDraftSave = true; suppressingInputNotify = true
        input = next
        suppressingInputNotify = false; suppressingDraftSave = false
        if changed { notifyExternalDraftChange() }
    }
    func clearDraftNow(_ key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        let ts = Int64(Date().timeIntervalSince1970 * 1000)
        var clearedAny = false
        for dk in draftAliasKeys(for: k) {
            if !(uiDrafts[dk] ?? "").isEmpty { clearedAny = true }
            draftSaveTasks[dk]?.cancel()
            draftSaveTasks.removeValue(forKey: dk)
            uiDrafts.removeValue(forKey: dk)
            uiDraftTimestamps[dk] = ts
            knownServerDraftKeys.remove(dk)
            dirtyDraftKeys.remove(dk)
        }
        persistDraftsToDefaultsNow()
        if clearedAny { notifyExternalDraftChange() }
    }
    func restoreFailedDraft(_ raw: String, forKey key: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty, !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        if !k.hasPrefix("task:") && sessionDraftKey == k {
            suppressingInputNotify = true
            input = Composer.mergeRestoredDraft(raw, current: input)
            suppressingInputNotify = false
        } else {
            saveDraftSilently(k, Composer.mergeRestoredDraft(raw, current: uiDrafts[k] ?? ""))
        }
        notifyExternalDraftChange()
        persistDraftsToDefaultsNow()
    }
    @discardableResult
    func beginOptimisticSend(draftKey: String, extraDraftKeys: [String] = [], raw: String, draftFiles batch: [URL], text: String, uploadFiles: [URL], taskId: Int?, projectSlug: String, folder: String = "", forceNewSession: Bool = false, queue: Bool = false, persistOutbox: Bool = true) -> String {
        let k = draftKey.trimmingCharacters(in: .whitespacesAndNewlines), outbox = PendingAttachment.partitionForOutbox(text: text, files: uploadFiles), cleanText = outbox.text.trimmingCharacters(in: .whitespacesAndNewlines)
        var clientMsgId = UUID().uuidString
        if persistOutbox && (!cleanText.isEmpty || !outbox.uploadPaths.isEmpty) {
            let entry = DurableOutboxEntry(clientMsgId: clientMsgId, draftKey: k, taskId: taskId, projectSlug: projectSlug, text: outbox.text, attachmentPaths: outbox.uploadPaths, createdAt: Int64(Date().timeIntervalSince1970 * 1000), attempts: 0, folder: folder.isEmpty ? nil : folder, rawDraft: raw.isEmpty ? nil : raw, forceNewSession: forceNewSession ? true : nil, queue: queue ? true : nil)
            clientMsgId = DurableOutboxStore.shared.enqueue(entry).clientMsgId
        }
        DurableOutboxStore.shared.markInFlight(clientMsgId, draftKey: k, raw: raw, files: batch)
        for key in ([k] + extraDraftKeys.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty && $0 != k }) {
            draftSaveTasks[key]?.cancel(); draftSaveTasks.removeValue(forKey: key); uiDrafts.removeValue(forKey: key)
            if !key.hasPrefix("task:") && sessionDraftKey == key { suppressingDraftSave = true; suppressingInputNotify = true; input = ""; suppressingInputNotify = false; suppressingDraftSave = false }
            if !batch.isEmpty, var cur = self.draftFiles[key] { cur.removeAll { batch.contains($0) }; if cur.isEmpty { self.draftFiles.removeValue(forKey: key) } else { self.draftFiles[key] = cur } }
        }
        notifyExternalDraftChange()
        return clientMsgId
    }
    func finishOptimisticSend(clientMsgId: String, draftKey: String, extraDraftKeys: [String] = [], raw: String, draftFiles batch: [URL], ok: Bool) {
        let k = draftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if ok {
            DurableOutboxStore.shared.markDelivered(clientMsgId: clientMsgId)
            for key in ([k] + extraDraftKeys.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty && $0 != k }) where (uiDrafts[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { clearDraftNow(key) }
            persistDraftsToDefaultsNow(); persistDraftFiles(); return
        }
        if applyingUpdateRestart || lastApiFailureWasTransient {
            DurableOutboxStore.shared.endInFlight(clientMsgId, keepPersistedOutbox: true); persistDraftsToDefaultsNow(); persistDraftFiles()
            if !applyingUpdateRestart { flash("Saved to outbox — will send automatically when Hive reconnects") }; return
        }
        DurableOutboxStore.shared.endInFlight(clientMsgId, keepPersistedOutbox: false); restoreFailedDraft(raw, forKey: k); restoreFailedFiles(batch, forKey: k); persistDraftsToDefaultsNow()
    }

    // MARK: - Optimistic Waiting / Approval Guard
    static func shouldOptimisticallyClearWaitingOnFreeText(_ t: TaskItem) -> Bool {
        t.status == "needs" && t.clarifyOptions.isEmpty && t.clarifyFields.isEmpty && t.question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private static func clearWaitingFields(_ t: inout TaskItem) {
        t.status = "working"; t.why = ""; t.need = ""; t.needsKind = ""; t.needsIsError = false
        t.question = ""; t.clarifyOptions = []; t.clarifyFields = []; t.workspaceDecision = false; t.hasPendingApproval = false
    }
    @discardableResult
    func markWaitingClearedOptimistically(taskIds: [Int], approvalId: String? = nil, nowMs: Int64? = nil) -> Int {
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        stateMutationGen &+= 1; let gen = stateMutationGen; stateEtag = ""
        var ids = Set(taskIds.filter { $0 > 0 })
        var agentIds = Set<Int>()
        for t in tasks where ids.contains(t.id) && t.agentId > 0 { agentIds.insert(t.agentId) }
        if let lt = loadedTask, ids.contains(lt.id), lt.agentId > 0 { agentIds.insert(lt.agentId) }
        if let aid = approvalId, !aid.isEmpty {
            if let ap = approvals.first(where: { $0.id == aid }) {
                if ap.taskId > 0 { ids.insert(ap.taskId) }
                if ap.agentId > 0 { agentIds.insert(ap.agentId) }
            }
            optimisticDecidedApprovals[aid] = (at: wall, gen: gen)
            approvals.removeAll { $0.id == aid }
        }
        let hasApr = !(approvalId ?? "").isEmpty
        var clearedByProject: [String: Int] = [:]
        for i in tasks.indices {
            let t = tasks[i]
            let matchDirect = ids.contains(t.id)
            let matchAprSibling = hasApr && t.agentId > 0 && agentIds.contains(t.agentId) && t.status == "needs" && !t.effectiveNeedsIsError && (t.hasPendingApproval || t.progress.lowercased().contains("waiting for approval"))
            if matchDirect || matchAprSibling {
                optimisticClearedWaiting[t.id] = (baseUpdated: t.updated, at: wall, gen: gen)
                if t.status == "needs" {
                    if !t.isPausedNonOwner && !t.isOwnerTask {
                        let canon = CalmRailModel.canonicalProjectSlug(t.project, projects: projects).lowercased()
                        if !canon.isEmpty { clearedByProject[canon, default: 0] += 1 }
                    }
                    Self.clearWaitingFields(&tasks[i])
                }
            }
        }
        if !clearedByProject.isEmpty {
            for i in projects.indices {
                if let dec = clearedByProject[projects[i].slug.lowercased()], let cur = projects[i].serverWaitingCount {
                    projects[i].serverWaitingCount = max(0, cur - dec)
                }
            }
        }
        if var lt = loadedTask {
            let matchDirect = ids.contains(lt.id)
            let matchAprSibling = hasApr && lt.agentId > 0 && agentIds.contains(lt.agentId) && lt.status == "needs" && !lt.effectiveNeedsIsError && (lt.hasPendingApproval || lt.progress.lowercased().contains("waiting for approval"))
            if matchDirect || matchAprSibling {
                optimisticClearedWaiting[lt.id] = (baseUpdated: lt.updated, at: wall, gen: gen)
                if lt.status == "needs" { Self.clearWaitingFields(&lt); loadedTask = lt }
            }
        }
        for tid in ids where optimisticClearedWaiting[tid] == nil {
            optimisticClearedWaiting[tid] = (baseUpdated: 0, at: wall, gen: gen)
        }
        return gen
    }
    func rollbackOptimisticWaiting(gen: Int) {
        guard gen != 0 else { return }
        optimisticClearedWaiting = optimisticClearedWaiting.filter { $0.value.gen != gen }
        optimisticDecidedApprovals = optimisticDecidedApprovals.filter { $0.value.gen != gen }
    }
    func applyOptimisticWaitingState(to next: inout [TaskItem], approvals nextApprovals: inout [ApprovalItem], requestGen: Int, nowMs: Int64? = nil) {
        var ignoredProjects = projects
        applyOptimisticWaitingState(to: &next, approvals: &nextApprovals, projects: &ignoredProjects, requestGen: requestGen, nowMs: nowMs)
    }
    func applyOptimisticWaitingState(to next: inout [TaskItem], approvals nextApprovals: inout [ApprovalItem], projects nextProjects: inout [ProjectItem], requestGen: Int, nowMs: Int64? = nil) {
        guard !optimisticClearedWaiting.isEmpty || !optimisticDecidedApprovals.isEmpty else { return }
        let wall = nowMs ?? Int64(Date().timeIntervalSince1970 * 1000)
        let grace: Int64 = 15_000
        optimisticClearedWaiting = optimisticClearedWaiting.filter { (wall - $0.value.at) < grace }
        optimisticDecidedApprovals = optimisticDecidedApprovals.filter { (wall - $0.value.at) < grace }
        if !optimisticDecidedApprovals.isEmpty {
            let liveIds = Set(nextApprovals.map(\.id))
            for (aid, rec) in optimisticDecidedApprovals {
                if !liveIds.contains(aid) { optimisticDecidedApprovals.removeValue(forKey: aid) }
                else if requestGen < rec.gen || (wall - rec.at) < grace { nextApprovals.removeAll { $0.id == aid } }
            }
        }
        var clearedByProject: [String: Int] = [:]
        for i in next.indices {
            let tid = next[i].id
            guard let rec = optimisticClearedWaiting[tid] else { continue }
            if next[i].status != "needs" { optimisticClearedWaiting.removeValue(forKey: tid); continue }
            if requestGen >= rec.gen && rec.baseUpdated > 0 && next[i].updated > rec.baseUpdated {
                optimisticClearedWaiting.removeValue(forKey: tid); continue
            }
            if !next[i].isPausedNonOwner && !next[i].isOwnerTask {
                let canon = CalmRailModel.canonicalProjectSlug(next[i].project, projects: nextProjects).lowercased()
                if !canon.isEmpty { clearedByProject[canon, default: 0] += 1 }
            }
            Self.clearWaitingFields(&next[i])
        }
        if !clearedByProject.isEmpty {
            for i in nextProjects.indices {
                if let dec = clearedByProject[nextProjects[i].slug.lowercased()], let cur = nextProjects[i].serverWaitingCount {
                    nextProjects[i].serverWaitingCount = max(0, cur - dec)
                }
            }
        }
    }
    func scheduleDraftDefaultsPersist() {
        draftDefaultsPersistWork?.cancel()
        let w = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.persistDraftsToDefaultsNow()
        }
        draftDefaultsPersistWork = w
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4, execute: w)
    }
    /// Local-only O(1) draft write for live typing: zero server HTTP, zero `allTasks` alias scans, zero root `objectWillChange`.
    func saveDraftSilently(_ key: String, _ text: String) {
        let k = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !k.isEmpty else { return }
        let ts = Int64(Date().timeIntervalSince1970 * 1000)
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            uiDrafts.removeValue(forKey: k)
            if !DurableOutboxStore.shared.hasInFlightDraft(forKey: k) {
                uiDraftTimestamps[k] = ts
                scheduleDraftDefaultsPersist()
            }
            return
        }
        uiDrafts[k] = text
        uiDraftTimestamps[k] = ts
        scheduleDraftDefaultsPersist()
    }
    func setSessionDraftSilently(_ key: String, _ text: String) {
        suppressingDraftSave = true
        suppressingInputNotify = true
        input = text
        suppressingInputNotify = false
        suppressingDraftSave = false
        saveDraftSilently(key, text)
    }
    func saveDraft(_ key: String, _ text: String) {
        saveDraftSilently(key, text)
        draftExternalSeq &+= 1
    }
    static func deepMergeJSON(_ base: [String: Any], with patch: [String: Any]) -> [String: Any] {
        var out = base
        for (k, v) in patch {
            if let pd = v as? [String: Any], let bd = out[k] as? [String: Any] {
                out[k] = deepMergeJSON(bd, with: pd)
            } else {
                out[k] = v
            }
        }
        return out
    }
    func persistPendingViewState() {
        var raw: [String: String] = [:]
        for (k, obj) in pendingViewState {
            if let s = safeJSONString(obj) { raw[k] = s }
        }
        defaults.set(raw, forKey: "hive.pending_view_state")
    }
    func queuePendingViewState(taskId: Int, patch: [String: Any]) {
        guard taskId > 0, !patch.isEmpty else { return }
        let k = "\(taskId)"
        pendingViewState[k] = Self.deepMergeJSON(pendingViewState[k] ?? [:], with: patch)
        pendingViewStateSeq[k, default: 0] += 1
        persistPendingViewState()
    }
    func flushPendingViewState(taskId: Int? = nil) async {
        let keys: [String] = taskId.map { ["\($0)"] } ?? Array(pendingViewState.keys)
        for k in keys {
            guard let tid = Int(k), tid > 0, let payload = pendingViewState[k], !payload.isEmpty else { continue }
            guard !flushingViewState.contains(k) else { continue }
            let seq = pendingViewStateSeq[k] ?? 0
            flushingViewState.insert(k)
            let ok = await api("POST", "/api/tasks/\(tid)/state", body: payload, idempotent: true) != nil
            flushingViewState.remove(k)
            if ok {
                if (pendingViewStateSeq[k] ?? 0) == seq {
                    pendingViewState.removeValue(forKey: k)
                    persistPendingViewState()
                } else {
                    await flushPendingViewState(taskId: tid)
                }
            }
        }
    }
    func flushDirtyDrafts() async {
        if !dirtyDraftKeys.isEmpty {
            dirtyDraftKeys.removeAll()
            defaults.removeObject(forKey: "hive.dirty_draft_keys")
        }
        if DurableOutboxStore.shared.hasPending { await drainDurableOutbox() }
    }

    nonisolated static func resolveLocalSubagent(_ sub: SubagentItem, parentAgent: String, home: String = NSHomeDirectory()) -> (kind: String, id: String, prompt: String) {
        let parts = parentAgent.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
        let rawK = parts.first?.lowercased() ?? "", pSid = parts.count > 1 ? parts[1] : ""
        let kind = rawK == "agy" ? "antigravity" : (["antigravity", "claude", "codex"].contains(rawK) ? rawK : "antigravity")
        let norm: (String) -> String = { String($0.split(whereSeparator: \.isWhitespace).joined(separator: " ").prefix(64)) }
        let unq: (Any?) -> String = { v in let r = (v as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines); return (r.hasPrefix("\"") ? (try? JSONDecoder().decode(String.self, from: Data(r.utf8))) : nil) ?? r }
        var bestId = sub.id, bestPrompt = sub.prompt
        guard kind == "antigravity", !pSid.isEmpty, !pSid.contains("/"), !pSid.contains("..") else { return (kind, bestId, bestPrompt) }
        let np = norm(sub.prompt)
        for root in ["/.gemini/antigravity/brain/", "/.gemini/antigravity-cli/brain/"] {
            let logs = home + root + pSid + "/.system_generated/logs/"
            let path = FileManager.default.fileExists(atPath: logs + "transcript_full.jsonl") ? logs + "transcript_full.jsonl" : logs + "transcript.jsonl"
            guard let data = try? Data(contentsOf: URL(fileURLWithPath: path)) else { continue }
            var pending: [(String, String)] = [], found: [(cid: String, role: String, prompt: String)] = []
            for line in String(decoding: data, as: UTF8.self).split(separator: "\n") {
                if line.contains("invoke_subagent"), let v = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any], (v["type"] as? String) == "PLANNER_RESPONSE" {
                    pending = ((v["tool_calls"] as? [[String: Any]]) ?? []).filter { ($0["name"] as? String) == "invoke_subagent" }.map { let a = ($0["args"] as? [String: Any]) ?? [:]; return (unq(a["Role"] ?? a["role"] ?? a["TypeName"]), unq(a["Prompt"] ?? a["prompt"])) }
                } else if line.contains("Created the following subagent:"), let v = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any],
                          let after = (v["content"] as? String)?.components(separatedBy: "Created the following subagent:").dropFirst().first,
                          let si = after.firstIndex(of: "{"), let ei = after[si...].firstIndex(of: "}"),
                          let o = (try? JSONSerialization.jsonObject(with: Data(String(after[si...ei]).utf8))) as? [String: Any],
                          let cid = (o["conversationId"] as? String) ?? (o["conversation_id"] as? String), !cid.isEmpty {
                    let m = pending.isEmpty ? ("", "") : pending.removeFirst(); found.append((cid, m.0, m.1))
                }
            }
            if let hit = found.first(where: { $0.cid == sub.id }) ?? (np.count >= 16 ? found.first(where: { norm($0.prompt) == np }) : nil) ?? (!sub.name.isEmpty ? { let ms = found.filter { $0.role == sub.name }; return ms.count == 1 ? ms[0] : nil }() : nil) {
                bestId = hit.cid; if hit.prompt.count > bestPrompt.count { bestPrompt = hit.prompt }; break
            }
        }
        return (kind, bestId, bestPrompt)
    }
    nonisolated static func mergeSubagentLog(local: [[String: Any]], server: [[String: Any]], sub: SubagentItem, extraPrompt: String = "") -> [[String: Any]] {
        var rows = (local.count > server.count || (!local.isEmpty && server.count <= 2)) ? local : server
        let prompt = extraPrompt.count > sub.prompt.count ? extraPrompt : sub.prompt
        if !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if let i = rows.firstIndex(where: { ($0["who"] as? String) == "owner" }) { if let cur = rows[i]["text"] as? String, prompt.count > cur.count { rows[i]["text"] = prompt } }
            else { rows.insert(["id": 0, "who": "owner", "text": prompt], at: 0) }
        }
        if !rows.contains(where: { ["agent", "worker"].contains(($0["who"] as? String) ?? "") }) && !sub.summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { rows.append(["id": (rows.last?["id"] as? Int ?? rows.count) + 1, "who": "agent", "text": sub.summary]) }
        return rows
    }
    nonisolated static func shouldFetchLocalSubagent(_ sub: SubagentItem) -> Bool {
        sub.kind != "child_task" && sub.kind != "project_subagent"
            && !sub.id.hasPrefix("task-") && !sub.id.hasPrefix("task:") && !sub.id.hasPrefix("agent-")
    }
    func fetchLocalSubagent(_ sub: SubagentItem, tid: Int) async -> (String, [[String: Any]]) {
        guard Self.shouldFetchLocalSubagent(sub) else { return (sub.prompt, []) }
        let sib = task.flatMap { cur in cur.agentName.contains(":") ? cur : (cur.agentId > 0 ? tasks.first(where: { $0.agentId == cur.agentId && $0.agentName.contains(":") }) : nil) }
        let pAgent = (sib?.agentName.contains(":") == true ? sib?.agentName : nil) ?? "\((task?.agentKind.isEmpty == false ? task?.agentKind : task?.provider) ?? ""):"
        let bin = Self.hiveBin
        return await Task.detached(priority: .userInitiated) { () -> (String, [[String: Any]]) in
            let r = Self.resolveLocalSubagent(sub, parentAgent: pAgent)
            guard !r.id.isEmpty, !r.id.hasPrefix("sub-"), !r.id.hasPrefix("toolu_"), !r.id.hasPrefix("call_") else { return (r.prompt, []) }
            let obj = (try? JSONSerialization.jsonObject(with: Data(Self.runSync(bin, ["transcript", "\(r.kind):\(r.id)", "0", "\(tid)", "0"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: false).1.utf8))) as? [String: Any]
            return (r.prompt, (obj?["found"] as? Bool == true ? obj?["rows"] as? [[String: Any]] : nil) ?? [])
        }.value
    }
    nonisolated static func shouldAutoPollInspectedSubagent(rightPanelOpen: Bool, activeTabKind: RightPanelTabKind?, sub: SubagentItem?) -> Bool {
        guard rightPanelOpen, let sub, activeTabKind == .subagent || activeTabKind == .subagents else { return false }
        let st = sub.status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return sub.isWorking || st == "needs" || sub.isPausedOrError
    }
    nonisolated static func mergedSubagentFromServer(_ current: SubagentItem, payload: [String: Any]?) -> SubagentItem {
        guard let d = payload, !d.isEmpty else { return current }
        let parsed = SubagentItem(d)
        let str = { (a: String, b: String) in a.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? b : a }
        return SubagentItem(
            id: current.id,
            kind: str(parsed.kind, current.kind),
            name: (parsed.name.isEmpty || parsed.name == "Subagent") ? current.name : parsed.name,
            status: (d["status"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? current.status,
            prompt: parsed.prompt.count >= current.prompt.count ? parsed.prompt : current.prompt,
            summary: str(parsed.summary, current.summary),
            activity: str(parsed.activity, current.activity),
            device: str(parsed.device, current.device),
            model: str(parsed.model, current.model),
            effort: str(parsed.effort, current.effort),
            taskId: current.taskId > 0 ? current.taskId : parsed.taskId,
            updated: max(parsed.updated, current.updated),
            hasHistory: current.hasHistory || parsed.hasHistory,
            needsKind: (d["needs_kind"] as? String) ?? current.needsKind,
            needsIsError: (d["needs_is_error"] as? Bool) ?? current.needsIsError,
            why: (d["why"] as? String) ?? current.why,
            need: (d["need"] as? String) ?? current.need,
            humanRequired: (d["human_required"] as? Bool) ?? current.humanRequired,
            hasPendingApproval: (d["has_pending_approval"] as? Bool) ?? current.hasPendingApproval,
            targetTaskIds: parsed.targetTaskIds.isEmpty ? current.targetTaskIds : parsed.targetTaskIds
        )
    }
    func openSubagentHistory(_ sub: SubagentItem, parentTaskId: Int? = nil) {
        let tid = (parentTaskId ?? 0) > 0 ? parentTaskId! : (selectedChat ?? sub.taskId)
        guard tid > 0 else { return }
        let live = subagents.first(where: { $0.id == sub.id }) ?? sub, expectedScope = rightPanelScopeKey
        inspectedSubagent = live; inspectedSubagentParentTaskId = tid; subagentLog = []; loadingSubagent = true
        Task {
            defer { if inspectedSubagent?.id == live.id && rightPanelScopeKey == expectedScope { loadingSubagent = false } }
            let local = await fetchLocalSubagent(live, tid: tid)
            guard rightPanelScopeKey == expectedScope else { return }
            if inspectedSubagent?.id == live.id && !local.1.isEmpty {
                subagentLog = Self.entries(Self.mergeSubagentLog(local: local.1, server: [], sub: live, extraPrompt: local.0), inTask: true)
                loadingSubagent = false
            }
            let enc = live.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? live.id
            let resp = (await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30)) as? [String: Any]
            guard rightPanelScopeKey == expectedScope else { return }
            let updatedSub = Self.mergedSubagentFromServer(live, payload: resp?["subagent"] as? [String: Any])
            let srvPrompt = updatedSub.prompt
            let merged = Self.entries(Self.mergeSubagentLog(local: local.1, server: resp?["log"] as? [[String: Any]] ?? [], sub: updatedSub, extraPrompt: local.0.count >= srvPrompt.count ? local.0 : srvPrompt), inTask: true)
            if inspectedSubagent?.id == live.id {
                if updatedSub != inspectedSubagent { inspectedSubagent = updatedSub }
                if merged != subagentLog { subagentLog = merged }
            }
        }
    }
    func refreshInspectedSubagent() {
        guard !refreshingInspectedSubagent else { return }
        let tid = inspectedSubagentParentTaskId > 0 ? inspectedSubagentParentTaskId : (selectedChat ?? 0)
        guard let sub = inspectedSubagent, tid > 0 else { return }
        let live = subagents.first(where: { $0.id == sub.id }) ?? sub, expectedScope = rightPanelScopeKey
        if live != sub { inspectedSubagent = live }
        refreshingInspectedSubagent = true
        Task {
            defer { refreshingInspectedSubagent = false }
            let local = await fetchLocalSubagent(live, tid: tid)
            guard rightPanelScopeKey == expectedScope else { return }
            let enc = live.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? live.id
            let resp = (await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30)) as? [String: Any]
            guard rightPanelScopeKey == expectedScope else { return }
            let updatedSub = Self.mergedSubagentFromServer(live, payload: resp?["subagent"] as? [String: Any])
            let srvPrompt = updatedSub.prompt
            let next = Self.entries(Self.mergeSubagentLog(local: local.1, server: resp?["log"] as? [[String: Any]] ?? [], sub: updatedSub, extraPrompt: local.0.count >= srvPrompt.count ? local.0 : srvPrompt), inTask: true)
            if inspectedSubagent?.id == live.id {
                let flippedDone = live.isWorking && !updatedSub.isWorking
                if updatedSub != inspectedSubagent { inspectedSubagent = updatedSub }
                if next != subagentLog { subagentLog = next }
                if flippedDone { refreshState() }
            }
        }
    }
    func settleTask(_ id: Int) { Task { _ = await api("POST", "/api/tasks/\(id)/end", body: ["done": true, "manual": true, "outcome": "Closed from Board"]); refreshState() } }
    func setTaskReviewed(_ t: TaskItem, reviewed: Bool, silent: Bool = false) {
        if reviewed && t.status == "working" { return }
        let prevVal = t.reviewedAt, wall = Int64(Date().timeIntervalSince1970 * 1000)
        if reviewed {
            let srvBase = max(t.updated, now), nextVal: Int64 = srvBase > 0 ? srvBase : max(wall, 1)
            optimisticUnreadAt.removeValue(forKey: t.id); optimisticReadAt[t.id] = (nextVal, wall)
            if let idx = tasks.firstIndex(where: { $0.id == t.id }) {
                let wasUnread = Self.isPanelTaskUnread(tasks[idx])
                tasks[idx].reviewedAt = nextVal; tasks[idx].checkedAt = max(tasks[idx].checkedAt, nextVal); tasks[idx].unreadUpdates = 0
                if wasUnread { adjustProjectUnreadDoneCount(for: tasks[idx], delta: -1) }
            }
        } else { recordOptimisticUnread(t.id, nowMs: wall) }
        Task {
            let r = await api("POST", "/api/tasks/\(t.id)/review", body: ["reviewed": reviewed], timeout: 10, idempotent: true, silent: silent) as? [String: Any]
            if r?["ok"] as? Bool == true {
                if reviewed, let rv = (r?["reviewed_at"] as? NSNumber)?.int64Value, rv > 0, optimisticReadAt[t.id]?.at == wall { optimisticReadAt[t.id] = (max(optimisticReadAt[t.id]?.ts ?? 0, rv), wall) }
            } else {
                let stale = reviewed ? (optimisticReadAt[t.id]?.at != wall) : (optimisticUnreadAt[t.id] != wall)
                if !stale {
                    if reviewed { optimisticReadAt.removeValue(forKey: t.id) } else { optimisticUnreadAt.removeValue(forKey: t.id) }
                    if let idx = tasks.firstIndex(where: { $0.id == t.id }) { tasks[idx].reviewedAt = prevVal }
                }
                if !silent { flash(reviewed ? "Couldn’t mark read" : "Couldn’t mark unread") }
            }
            refreshState()
        }
    }
    func refreshLocalAgyAuth() {
        let pe = loginPath, me = self
        Task.detached(priority: .utility) {
            let ok = Self.findCli("agy", pathEnv: pe).map { Self.runSync($0, ["login", "--status"], cwd: NSHomeDirectory(), pathEnv: pe).0 } ?? true
            await MainActor.run { if me.localAgySignedIn != ok { me.localAgySignedIn = ok } }
        }
    }
    func signInLocalAgyCli() {
        guard !signingInLocalAgy else { return }
        let pe = loginPath, me = self
        guard let agy = Self.findCli("agy", pathEnv: pe) else { flash("Antigravity CLI wasn’t found on this Mac."); return }
        signingInLocalAgy = true; statusNote = "Opening Antigravity sign-in in your browser…"
        Task.detached(priority: .userInitiated) {
            let p = Process(); p.executableURL = URL(fileURLWithPath: agy); p.arguments = ["login"]; p.currentDirectoryURL = URL(fileURLWithPath: NSHomeDirectory())
            p.environment = ProcessInfo.processInfo.environment.merging(["PATH": pe]) { _, v in v }
            p.standardInput = FileHandle.nullDevice; p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
            guard (try? p.run()) != nil else {
                await MainActor.run { me.signingInLocalAgy = false; me.statusNote = ""; me.flash("Couldn’t launch Antigravity sign-in.") }; return
            }
            var ok = false
            for _ in 0..<100 {
                try? await Task.sleep(for: .milliseconds(1200))
                ok = Self.runSync(agy, ["login", "--status"], cwd: NSHomeDirectory(), pathEnv: pe).0
                if ok || !p.isRunning { break }
            }
            if p.isRunning { p.terminate() }
            let signedIn = ok
            await MainActor.run {
                me.signingInLocalAgy = false; me.localAgySignedIn = signedIn; me.statusNote = ""
                if signedIn { me.flash("Antigravity signed in — delivering queued messages…"); me.retryExternalWakes() }
                else { me.flash("Antigravity sign-in didn’t finish yet. Try again when ready.") }
            }
        }
    }
}
