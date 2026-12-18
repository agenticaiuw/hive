import AppKit
import EventKit
import Foundation
import SafariServices
import Security
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Store Actions
extension IdeStore {
    // Moving between chats and pages.
    func openHive() { show(.agents) }
    func open(task id: Int, focusLogId: Int = 0) {
        catchupTaskId = nil
        self.focusLogId = focusLogId
        openSession(id, preferActivity: focusLogId > 0)
    }
    var catchupQueue: [TaskItem] {
        let user = sessions.filter { !$0.focus.isBackgroundService }
        return user.compactMap { sess -> TaskItem? in
            let t = sess.focus
            let maxChecked = sess.tasks.map(\.checkedAt).max() ?? t.checkedAt
            let unread = sess.tasks.map(\.unreadUpdates).reduce(0, +)
            if t.status == "done" { return isDoneReviewed(t) ? nil : t }
            if t.status == "needs" { return (maxChecked == 0 || unread > 0 || t.updated > maxChecked) ? t : nil }
            if IdeStore.active.contains(t.status) { return (maxChecked == 0 || unread > 0) ? t : nil }
            return nil
        }.sorted { a, b in
            let pa = a.status == "needs" ? 0 : (a.status == "done" ? 2 : 1)
            let pb = b.status == "needs" ? 0 : (b.status == "done" ? 2 : 1)
            return pa != pb ? pa < pb : a.updated > b.updated
        }
    }
    func markCaughtUp(_ t: TaskItem, advance: Bool = true) {
        guard t.status != "needs" else { return }
        let ts = max(now, Int64(Date().timeIntervalSince1970 * 1000))
        let seenId = max(latestRowId, max(log.last?.id ?? 0, t.checkedLogId))
        if t.status == "done" { markReviewed(t) }
        for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) {
            tasks[i].checkedAt = max(tasks[i].checkedAt, ts); tasks[i].checkedLogId = max(tasks[i].checkedLogId, seenId); tasks[i].unreadUpdates = 0
            if t.status == "done" { tasks[i].reviewedAt = max(tasks[i].reviewedAt, ts) }
        }
        if loadedTask?.id == t.id { loadedTask?.checkedAt = ts; loadedTask?.checkedLogId = seenId; loadedTask?.unreadUpdates = 0 }
        let nextLocal = catchupQueue.first { $0.id != t.id && (t.agentId == 0 || $0.agentId != t.agentId) }?.id
        Task {
            let r = await api("POST", "/api/tasks/\(t.id)/catchup/action", body: ["kind": "mark_caught_up", "log_id": seenId, "also_review": t.status == "done", "advance": advance], timeout: 20) as? [String: Any]
            await MainActor.run {
                if advance {
                    if let nid = (r?["next_task_id"] as? NSNumber)?.intValue, nid > 0, nid != t.id { open(task: nid) }
                    else if r?["close"] as? Bool == true || nextLocal == nil { show(.agents) }
                    else if let nid = nextLocal { open(task: nid) }
                } else { catchupRev += 1 }
            }
            refreshState()
        }
    }
    private func openSession(_ id: Int?, project: String = "", path: String = "", direct fresh: Bool = false, preferActivity: Bool = false) {
        page = .chat; selectedChat = id
        selectedProject = local?.task.project ?? project; attachedPath = local?.folder ?? path
        runTarget = attachedPath.isEmpty ? "all" : "local"
        showTerm = false; termLog = ""; termInput = ""; auditPlan = nil
        resetRemoteChat(keepCached: id); direct = fresh || (id == nil && inFolder)
        let targetTask = id.flatMap { tid in tasks.first { $0.id == tid } }
        let hasWs = targetTask.map { $0.hasView || ($0.status == "needs" && !$0.effectiveNeedsIsError) } ?? false
        sessionTab = (fresh || inFolder || preferActivity) ? .activity : (hasWs ? .workspace : .tasks)
        suppressingDraftSave = true; input = draft(for: activeDraftKey); suppressingDraftSave = false
        if let local { provider = local.provider; log = local.entries; latestRowId = log.count }
        if inFolder && provider.isEmpty { provider = providers.first { localExecutable($0.id) != nil }?.id ?? "" }
        refreshChat()
    }
    // A note in the top bar that clears itself.
    func flash(_ text: String) {
        statusNote = text
        Task { try? await Task.sleep(nanoseconds: 8_000_000_000); if statusNote == text { statusNote = "" } }
    }
    func newChat() { newAgent() }
    func show(_ p: Page, result: String = "") { searchResult = result; page = p; refreshState() }
    static func ago(_ now: Int64, _ at: Int64) -> String {
        let m = (now - at) / 60_000
        return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? "\(m)m" : m < 1440 ? "\(m / 60)h" : "\(m / 1440)d"
    }

    func addProjectFolder() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.prompt = "Attach"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let slug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        openSession(nil, project: slug, path: url.path)
    }

    func runTerminalCommand() {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; if cmd == "clear" { termLog = ""; return }
        termLog += "$ \(cmd)\n"
        let cwd = activeCwd, pe = loginPath, me = self
        Task.detached {
            let (_, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.termLog += out + (out.hasSuffix("\n") ? "" : "\n") }
        }
    }

    func loginProvider(_ id: String) {
        statusNote = "Starting server sign-in…"
        Task {
            let v = await api("POST", "/api/accounts/login", body: ["provider": id], timeout: 20)
            statusNote = ""
            applyAccounts(v)
            if let u = providers.first(where: { $0.id == id })?.loginUrl, !u.isEmpty, let url = URL(string: u) {
                NSWorkspace.shared.open(url)
            }
        }
    }

    func submitAccountCode(_ id: String) {
        let code = (authCodes[id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.isEmpty else { return }
        authCodes[id] = ""
        statusNote = "Completing sign-in…"
        Task {
            let v = await api("POST", "/api/accounts/code", body: ["provider": id, "code": code], timeout: 20)
            statusNote = ""
            applyAccounts(v)
        }
    }

    func setDefaultProvider(_ id: String) {
        Task {
            if let v = await api("POST", "/api/accounts/default", body: ["provider": id]) {
                applyAccounts(v)
                provider = id
            }
        }
    }
    // The coding tools on this Mac and whether Hive's MCP and hooks reach them; `connect` first wires one in ("all": every tool).
    // The result lands in `connectResult` beside the Connect buttons, not the top bar (a Reinstall may be holding that).
    func scanHarnesses(connect id: String? = nil) {
        if id != nil {
            guard !connectingHarnesses else { return }
            connectingHarnesses = true; connectResult = ""; connectFailed = false
        }
        let bin = Self.hiveBin, me = self
        Task.detached {
            let wired = id.map { Self.runSync(bin, ["connect", $0], cwd: NSHomeDirectory(), pathEnv: "") }
            let (_, out) = Self.runSync(bin, ["detect"], cwd: NSHomeDirectory(), pathEnv: "")
            let found = ((try? JSONSerialization.jsonObject(with: Data(out.utf8))) as? [[String: Any]] ?? []).map {
                HarnessItem(id: $0["id"] as? String ?? "", name: $0["name"] as? String ?? "", installed: $0["installed"] as? Bool ?? false, mcp: $0["mcp"] as? Bool ?? false, hooks: $0["hooks"] as? Bool ?? false)
            }
            if wired != nil { try? await Task.sleep(nanoseconds: 500_000_000) }   // wiring takes milliseconds; let the click visibly register
            await MainActor.run {
                if !found.isEmpty { me.harnesses = found }
                guard let id, let wired else { return }
                let ok = wired.0, why = wired.1.trimmingCharacters(in: .whitespacesAndNewlines)
                let names = me.harnesses.filter { $0.installed && $0.mcp && (id == "all" || $0.id == id) }.map(\.name)
                me.connectingHarnesses = false
                me.connectFailed = !ok || names.isEmpty
                me.connectResult = !ok ? (why.isEmpty ? "Couldn’t connect your coding tools." : "Couldn’t connect: \(why)")
                    : !names.isEmpty ? "Connected: \(names.joined(separator: ", "))"
                    : id == "all" ? "No coding tools found on this Mac yet." : "Couldn’t confirm the connection."
                me.refreshProviders()
            }
        }
    }
    private func displayLocal(_ thread: LocalSession) {
        objectWillChange.send()
        if local === thread { log = thread.entries; latestRowId = log.count }
    }
    private func runLocal(_ exe: String, _ text: String, folder: String) -> Bool {
        let id = selectedChat ?? -(localSessions.count + 1)
        let thread = local ?? LocalSession(TaskItem(id: id, title: String(text.prefix(90)), status: "working", project: selectedProject, need: "", updated: 0, mode: "direct", device: Host.current().localizedName ?? "This Mac"), folder: folder, provider: provider)
        guard thread.process == nil else { flash("Wait for the current turn to finish."); return false }
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: exe); process.currentDirectoryURL = URL(fileURLWithPath: folder)
        process.arguments = Self.localCliArgs(prov: thread.provider, text: text, cwd: folder, mode: mode, effort: effort, sid: thread.sid, model: model)
        process.environment = ProcessInfo.processInfo.environment.merging(["PATH": loginPath]) { _, path in path }
        process.standardInput = FileHandle.nullDevice; process.standardOutput = pipe; process.standardError = pipe
        do { try process.run() } catch { flash(error.localizedDescription); return false }
        thread.process = process; thread.task.status = "working"; thread.task.updated = Int64(Date().timeIntervalSince1970 * 1000)
        thread.append("owner", text)
        localSessions[id] = thread; selectedChat = id; direct = false; dashboard = false; ownerSendRevision &+= 1
        displayLocal(thread)
        Task {
            do {
                for try await line in pipe.fileHandleForReading.bytes.lines {
                    thread.consume(line); displayLocal(thread)
                }
            } catch { thread.append("hive", error.localizedDescription) }
            await Task.detached { process.waitUntilExit() }.value
            thread.process = nil
            if thread.task.status != "dropped" {
                thread.task.status = process.terminationStatus == 0 ? "done" : "needs"
                if process.terminationStatus != 0 {
                    thread.task.progress = "CLI exited with status \(process.terminationStatus)."
                    thread.append("hive", thread.task.progress)
                }
            }
            thread.task.updated = Int64(Date().timeIntervalSince1970 * 1000)
            displayLocal(thread)
        }
        return true
    }

    private func localExecutable(_ provider: String) -> String? {
        let name = provider == "antigravity" ? "agy" : provider
        return ["codex", "claude", "agy"].contains(name) ? Self.findCli(name, pathEnv: loginPath) : nil
    }
    func send(_ draft: String, files: [URL], auditPlan: [String: Any]? = nil) async -> Bool {
        let tid = selectedChat, proj = selectedProject, cwd = activeCwd, folder = chatFolder, m = mode, eff = effort, prov = provider, mod = model, fresh = selectedChat == nil && (direct || !folder.isEmpty)
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var previewParts = trimmed.isEmpty ? [] : [trimmed]
        for url in files { previewParts.append("Attachment: \(url.path)") }
        let previewText = previewParts.joined(separator: "\n\n")
        guard !previewText.isEmpty else { return false }
        if (!vmConnected || local != nil), !folder.isEmpty && FileManager.default.fileExists(atPath: folder),
           let exe = localExecutable(local?.provider ?? prov) {
            return runLocal(exe, previewText, folder: folder)
        }
        if local != nil { flash("Local CLI or folder unavailable."); return false }
        let transferredPath = transferredWorkspaces[folder]
        let sessionFolder = transferredPath ?? folder
        let onMac = vmConnected && !folder.isEmpty && transferredPath == nil
        let pid = nextPendingId; nextPendingId -= 1
        pendingMessages.append(PendingMessage(id: pid, target: tid, folder: folder, text: previewText))
        if selectedChat == tid && chatFolder == folder {
            ownerSendRevision &+= 1
            applyLog(target: tid, folder: folder)
        }
        let previous = sendQueue
        let task = Task<Bool, Never> {
            await previous?.value
            var parts = [trimmed]
            for url in files {
                guard let encoded = await Task.detached(priority: .userInitiated, operation: { () -> String? in
                    let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= 25 * 1024 * 1024,
                          let data = try? Data(contentsOf: url) else { return nil }
                    return data.base64EncodedString()
                }).value,
                      let name = url.lastPathComponent.addingPercentEncoding(withAllowedCharacters: .alphanumerics),
                      let result = await api("POST", "/api/files?node=mac&name=\(name)", body: ["data": encoded], timeout: 120) as? [String: Any],
                      let path = result["path"] as? String else {
                    pendingMessages.removeAll { $0.id == pid }
                    if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                    flash("Couldn't attach \(url.lastPathComponent). Files must be readable and 25 MB or smaller."); return false
                }
                parts.append("Attachment: \(path)")
            }
            let text = parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
            guard !text.isEmpty else {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                return false
            }
            statusNote = ""
            let reqEff = eff == "default" ? "" : eff
            let ok: Any?
            if let tid {
                var mb: [String: Any] = ["text": text]; if m == "plan" { mb["mode"] = "plan" }
                ok = await api("POST", "/api/tasks/\(tid)/message", body: mb, timeout: 30)
            } else if fresh {
                var sb: [String: Any] = ["prompt": text, "folder": sessionFolder, "project": folder.isEmpty ? "" : proj, "provider": prov, "model": mod, "effort": reqEff, "node": "mac", "edit_on_device": onMac, "workspace_transferred": transferredPath != nil, "nodes": onMac ? ["vm", "mac"] : ["vm"]]
                if m == "plan" { sb["mode"] = "plan" }
                if let auditPlan { sb["audit_plan"] = auditPlan }
                ok = await api("POST", "/api/sessions", body: sb, timeout: 30)
            } else { ok = await api("POST", "/api/requests", body: ["text": text, "node": "mac", "context": ["project": proj, "folder": cwd, "mode": m, "effort": reqEff, "provider": prov, "model": mod]], timeout: 30) }
            if ok == nil {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == tid && chatFolder == folder { applyLog(target: tid, folder: folder) }
                if statusNote.isEmpty { flash("Can’t reach Hive; your draft is saved") }
            } else if fresh {
                pendingMessages.removeAll { $0.id == pid }
                if selectedChat == nil, chatFolder == folder, let id = (ok as? [String: Any])?["id"] as? Int { open(task: id) }
            } else if let idx = pendingMessages.firstIndex(where: { $0.id == pid }) {
                pendingMessages[idx].sent = true
            }
            refreshState(); refreshChat(); return ok != nil
        }
        sendQueue = Task { _ = await task.value }
        return await task.value
    }

    nonisolated static func localCliArgs(prov: String, text: String, cwd: String, mode: String, effort: String, sid: String?, model: String = "") -> [String] {
        switch prov {
        case "codex":
            var config: [String] = model.isEmpty ? [] : ["--model", model]
            if effort != "default" { config += ["-c", "model_reasoning_effort=\"\(effort)\""] }
            if let s = sid { return ["exec", "resume", s, "--json"] + config + [text] }
            var a = ["exec", "--json", "--skip-git-repo-check", "--cd", cwd] + config
            a += mode == "plan" ? ["-s", "read-only", text] : ["--dangerously-bypass-approvals-and-sandbox", text]
            return a
        case "claude":
            var a = ["-p", text, "--output-format", "stream-json", "--verbose", "--permission-mode", mode == "plan" ? "plan" : "bypassPermissions"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default", !["-low", "-medium", "-high", "-xhigh", "-max", "-minimal", "-none"].contains(where: { model.hasSuffix($0) }) { a += ["--effort", effort] }
            if let s = sid { a += ["--resume", s] }
            return a
        default:
            var a = ["--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default", !["-low", "-medium", "-high", "-xhigh", "-max", "-minimal", "-none"].contains(where: { model.hasSuffix($0) }) { a += ["--effort", effort] }
            if let s = sid { a += ["--conversation", s] }
            return a + ["--print", text]
        }
    }

    func addRule(scope: String = "") {
        let t = ruleInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; ruleInput = ""
        let check = ruleCheck.trimmingCharacters(in: .whitespacesAndNewlines); ruleCheck = ""
        Task { _ = await api("POST", "/api/rules", body: ["text": t, "quote": t, "scope": scope, "check_cmd": check]); refreshState() }
    }
    func deleteRule(_ id: Int) { Task { _ = await api("DELETE", "/api/rules/\(id)"); refreshState() } }
    func revokeAutoAllow(_ id: Int) {
        autoAllows.removeAll { $0.id == id }
        Task { _ = await api("DELETE", "/api/objects/\(id)"); refreshState() }
    }
    func loadUsage(kind: String, id: Int) {
        guard id > 0 else { return }
        let key = "\(kind):\(id)"; guard !usageLoading.contains(key) else { return }
        usageLoading.insert(key)
        Task {
            defer { usageLoading.remove(key) }
            if let r = await api("GET", "/api/telemetry/usage?kind=\(kind)&id=\(id)") as? [String: Any], let evs = r["events"] as? [[String: Any]] {
                usageCache[key] = evs.enumerated().map { UsageEvent.parse($0.element, idx: $0.offset) }
            } else if usageCache[key] == nil { usageCache[key] = [] }
        }
    }
    func answerClarification(task: Int, option: ClarifyOption) {
        Task {
            _ = await api("POST", "/api/tasks/\(task)/clarify", body: ["option_index": option.index, "choice": option.label, "detail": option.detail])
            refreshState(); if selectedChat == task { refreshChat() }
        }
    }
    func overrideRule(_ id: Int) {
        Task {
            if let r = await api("POST", "/api/rules/\(id)/override", body: [:]) as? [String: Any] {
                let ov = (r["overrides"] as? NSNumber)?.intValue, noisy = (r["noisy"] as? Bool) ?? ((r["noisy"] as? NSNumber).map { $0.intValue != 0 })
                if let i = rules.firstIndex(where: { $0.id == id }) {
                    if let ov { rules[i].overrides = ov }; if let noisy { rules[i].noisy = noisy }
                }
                if noisy == false, let ov { flash("Flagged R\(id) (\(ov) override\(ov == 1 ? "" : "s"))") }
            }
            refreshState()
        }
    }
    func dismissAuditPlan() { auditPlan = nil }
    func toggleAuditStep(_ id: String) {
        guard var plan = auditPlan, let i = plan.steps.firstIndex(where: { $0.id == id }) else { return }
        plan.steps[i].enabled.toggle(); auditPlan = plan
    }
    func loadAuditPlan() {
        guard inFolder, !loadingAuditPlan else { return }
        loadingAuditPlan = true
        let cwd = activeCwd, proj = selectedProject, bin = Self.hiveBin, pe = loginPath, me = self
        Task {
            defer { me.loadingAuditPlan = false }
            if FileManager.default.fileExists(atPath: cwd) {
                let raw = await Task.detached { Self.runSync(bin, ["audit", cwd], cwd: cwd, pathEnv: pe) }.value
                if raw.0, let obj = try? JSONSerialization.jsonObject(with: Data(raw.1.utf8)) as? [String: Any] {
                    me.auditPlan = CodebaseAuditPlan.parse(obj); return
                }
            }
            if let obj = await me.api("POST", "/api/audit/plan", body: ["folder": cwd, "project": proj], timeout: 30) as? [String: Any] {
                me.auditPlan = CodebaseAuditPlan.parse(obj)
            } else {
                me.flash("Couldn’t scan this folder for an audit plan.")
            }
        }
    }
    func startCodebaseAudit() {
        guard let plan = auditPlan else { return }
        guard plan.steps.contains(where: \.enabled) else { flash("Select at least one audit step."); return }
        let prompt = "Audit codebase: \(plan.name)", payload = plan.payload
        auditPlan = nil
        Task { _ = await send(prompt, files: [], auditPlan: payload) }
    }
    func startPersonalAudit(exclude: [String], focus: String, continuous: Bool = true, provider chosenProvider: String? = nil, model chosenModel: String? = nil, effort chosenEffort: String? = nil) {
        let p = (chosenProvider?.isEmpty == false ? chosenProvider : nil) ?? provider
        let m = chosenModel ?? (chosenProvider == nil ? activeModel : "")
        let e = chosenEffort ?? (chosenProvider == nil ? activeEffort : "")
        var body: [String: Any] = [
            "title": "Index My Life",
            "node": "mac",
            "personal_audit": ["exclude": exclude, "mode": "full", "focus": focus.trimmingCharacters(in: .whitespacesAndNewlines), "continuous": continuous],
        ]
        if !p.isEmpty { body["provider"] = p }
        if !m.isEmpty { body["model"] = m }
        if !e.isEmpty && e != "default" { body["effort"] = e }
        Task {
            guard let r = await api("POST", "/api/sessions", body: body, timeout: 30) as? [String: Any],
                  let tid = (r["id"] as? NSNumber)?.intValue, tid > 0 else { return }
            flash("Started Index My Life")
            open(task: tid)
            refreshState()
        }
    }
    func setIndexLifeContinuous(_ enabled: Bool) {
        Task { _ = await api("POST", "/api/index-life/config", body: ["enabled": enabled]); refreshState() }
    }
    func refreshMacPasswordStatus() {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        let saved = SecItemCopyMatching(q as CFDictionary, nil) == errSecSuccess
        if saved != macPasswordSaved { macPasswordSaved = saved }
    }
    func saveMacPassword(_ pw: String) -> Bool {
        let data = Data(pw.utf8)
        guard !data.isEmpty else { return false }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
        ]
        var st = SecItemUpdate(query as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        if st == errSecItemNotFound {
            var add = query; add[kSecValueData as String] = data
            st = SecItemAdd(add as CFDictionary, nil)
        }
        refreshMacPasswordStatus()
        if st == errSecSuccess { flash("Saved Mac password in Keychain."); return true }
        flash("Couldn’t save Mac password (status \(st))."); return false
    }
    func deleteMacPassword() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "local.personal-agent.authentication",
            kSecAttrAccount as String: "mac",
        ]
        _ = SecItemDelete(query as CFDictionary)
        refreshMacPasswordStatus(); flash("Removed Mac password from Keychain.")
    }
    func addCredential(site: String, username: String, password: String) async -> Bool {
        guard await api("POST", "/api/credentials", body: ["site": site, "username": username, "password": password]) != nil else { return false }
        flash("Saved login for \(site)")
        if let c = await api("GET", "/api/credentials") as? [String: Any], let rows = c["credentials"] as? [[String: Any]] {
            credentials = rows.map(SavedCredential.init)
        }
        return true
    }
    func removeCredential(_ cred: SavedCredential) {
        Task {
            guard await api("DELETE", "/api/credentials", body: ["site": cred.site, "username": cred.username]) != nil else { return }
            credentials.removeAll { $0.id == cred.id }
            flash("Removed saved login for \(cred.site)")
        }
    }
    func updateTaskConfig(provider: String? = nil, model: String? = nil, effort: String? = nil, resume: Bool = false) {
        guard let tid = selectedChat, tid > 0 else { return }
        var body: [String: Any] = [:]
        if let provider, !provider.isEmpty { body["provider"] = provider }
        if let model { body["model"] = model }
        if let effort { body["effort"] = effort }
        if resume { body["resume"] = true }
        guard !body.isEmpty else { return }
        Task {
            guard let res = await api("POST", "/api/tasks/\(tid)/config", body: body, timeout: 15) as? [String: Any] else {
                if !lastFailure.isEmpty { flash("Couldn’t update model/effort: \(lastFailure)") }
                return
            }
            let resumed = res["resumed"] as? Bool ?? false
            if let idx = tasks.firstIndex(where: { $0.id == tid }) {
                if let p = res["provider"] as? String, !p.isEmpty { tasks[idx].provider = p; tasks[idx].agentKind = p }
                if let m = res["model"] as? String { tasks[idx].agentModel = m }
                if let e = res["effort"] as? String { tasks[idx].agentEffort = e }
                if resumed { tasks[idx].status = "working"; tasks[idx].why = ""; tasks[idx].need = ""; flash("Switched — resuming now") }
                else if tasks[idx].status == "working" { flash("Updated — applies on next turn") }
            }
            refreshState(); if resumed { refreshChat() }
        }
    }
    func openSubagentHistory(_ sub: SubagentItem) {
        if sub.kind == "child_task" && sub.taskId > 0 { open(task: sub.taskId); return }
        guard let tid = selectedChat, tid > 0 else { return }
        inspectedSubagent = sub; subagentLog = []; loadingSubagent = true
        let enc = sub.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sub.id
        Task {
            defer { if inspectedSubagent?.id == sub.id { loadingSubagent = false } }
            guard let resp = await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30) as? [String: Any],
                  inspectedSubagent?.id == sub.id else { return }
            subagentLog = Self.entries(resp["log"] as? [[String: Any]] ?? [], inTask: true)
        }
    }
    func refreshInspectedSubagent() {
        guard let sub = inspectedSubagent, sub.kind != "child_task", let tid = selectedChat, tid > 0 else { return }
        let enc = sub.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? sub.id
        Task {
            guard let resp = await api("GET", "/api/tasks/\(tid)/subagent/\(enc)", timeout: 30) as? [String: Any],
                  inspectedSubagent?.id == sub.id else { return }
            let next = Self.entries(resp["log"] as? [[String: Any]] ?? [], inTask: true)
            if next != subagentLog { subagentLog = next }
        }
    }
    func resolveTargetPath(_ raw: String, scope: String = "") -> String? {
        let p = (raw.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
        guard !p.isEmpty else { return nil }
        if p.hasPrefix("/") { return FileManager.default.fileExists(atPath: p) ? p : nil }
        var roots = [activeCwd, NSHomeDirectory() + "/hive"] + projects.map(\.path)
        if scope.hasPrefix("folder:") { roots.insert(String(scope.dropFirst(7)), at: 0) }
        else if scope.hasPrefix("project:"), let path = projects.first(where: { $0.slug == String(scope.dropFirst(8)) })?.path { roots.insert(path, at: 0) }
        return roots.filter { !$0.isEmpty }.lazy.map { URL(fileURLWithPath: ($0 as NSString).appendingPathComponent(p)).standardized.path }.first { FileManager.default.fileExists(atPath: $0) }
    }
    func openTarget(_ target: String, scope: String = "") {
        let t = target.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }
        if let u = URL(string: t), ["http", "https"].contains(u.scheme ?? "") { NSWorkspace.shared.open(u); return }
        guard let path = resolveTargetPath(t, scope: scope) else { flash("File not found locally: \(t)"); return }
        let u = URL(fileURLWithPath: path)
        if ["app", "command", "tool", "workflow"].contains(u.pathExtension.lowercased()) || !NSWorkspace.shared.open(u) {
            NSWorkspace.shared.activateFileViewerSelecting([u])
        }
    }
    func settleTask(_ id: Int) { Task { _ = await api("POST", "/api/tasks/\(id)/end", body: ["done": true, "manual": true, "outcome": "Closed from Board"]); refreshState() } }
    func pauseTask(_ id: Int) {
        if let local, local.task.id == id { if let p = local.process, p.isRunning { p.terminate() }; local.task.status = "idle"; flash("Paused."); return }
        guard id > 0 else { return }
        Task { if await api("POST", "/api/tasks/\(id)/pause", body: [:]) != nil { flash("Paused.") }; refreshState(); refreshChat() }
    }
    func resumeTask(_ id: Int) {
        guard id > 0 else { return }
        Task { if await api("POST", "/api/tasks/\(id)/resume", body: [:]) != nil { flash("Resumed.") }; refreshState(); refreshChat() }
    }
    func retireTask(_ id: Int, title: String = "", confirm: Bool = true) {
        if confirm {
            let a = NSAlert(); a.messageText = "Retire agent?"; a.informativeText = "Stops and retires \"\(title.isEmpty ? "this agent" : title)\" so it leaves Needs You / Active Now."
            a.addButton(withTitle: "Retire"); a.addButton(withTitle: "Cancel")
            guard a.runModal() == .alertFirstButtonReturn else { return }
        }
        if let local, local.task.id == id { local.task.status = "dropped"; if let p = local.process, p.isRunning { p.terminate() }; openHive(); flash("Retired."); return }
        guard id > 0 else { return }
        tasks.removeAll { $0.id == id }; if loadedTask?.id == id { loadedTask = nil }; if selectedChat == id { openHive() }
        Task { _ = await api("POST", "/api/tasks/\(id)/drop"); flash("Retired."); refreshState() }
    }
    func dropSelectedTask() { if let tid = selectedChat ?? local?.task.id { retireTask(tid, title: task?.displayTitle ?? "") } }
    func loadPairTicket(rotate: Bool = false) {
        Task {
            if let r = await api(rotate ? "POST" : "GET", "/api/pair/ticket", body: rotate ? [:] : nil) as? [String: Any],
               let t = r["ticket"] as? String {
                pairTicket = t
                if rotate { flash("Generated a new pairing code.") }
            }
        }
    }
    func copyPairTicket() {
        guard !pairTicket.isEmpty else { return }
        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(pairTicket, forType: .string)
        flash("Copied pairing link to clipboard.")
    }
    func loadChangelog() { Task { if let r = await api("GET", "/api/changelog") as? [String: Any] { showBuild("What’s in this build", r) } } }
    private func showBuild(_ note: String, _ r: [String: Any]) { buildNote = note; buildChanges = r["changes"] as? [String] ?? [] }

    func openApp(_ slug: String) { if let n = node, let url = URL(string: "\(n.base)/app/\(slug)?key=\(n.token)") { NSWorkspace.shared.open(url) } }
    func exportApp(_ slug: String) {
        Task {
            guard let data = await apiData("GET", "/api/apps/\(slug)/export") else { return }
            let panel = NSSavePanel(); panel.nameFieldStringValue = "\(slug).hive-addon.json"
            guard panel.runModal() == .OK, let url = panel.url else { return }
            do { try data.write(to: url); flash("Exported \(url.lastPathComponent)") } catch { flash(error.localizedDescription) }
        }
    }
    func importApp() {
        let panel = NSOpenPanel(); panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        guard let data = try? Data(contentsOf: url), let addon = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { flash("That file isn’t a Hive add-on."); return }
        Task { if await api("POST", "/api/apps/import", body: addon) != nil { flash("Added \(url.lastPathComponent)") }; refreshState() }
    }
    // The community Marketplace, best match and most votes first. A slower answer to an older search never replaces a newer one.
    func searchMarket(_ query: String) {
        marketQuery = query
        Task {
            let r = await api("GET", "/api/addons/marketplace?q=\(query.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")") as? [String: Any]
            if query == marketQuery { market = (r?["addons"] as? [[String: Any]] ?? []).map(AppItem.init) }
        }
    }
    func installAddon(_ slug: String) { Task { if await api("POST", "/api/addons/install", body: ["slug": slug], timeout: 60) != nil { flash("Installed") }; refreshState() } }
    // Opens a session whose live view is the interface itself: point at any part of it (⌖) and say what to change.
    func tweakApp(_ slug: String) {
        Task { if let r = await api("POST", "/api/apps/\(slug)/tweak", body: [:]) as? [String: Any], let id = r["id"] as? Int { refreshState(); open(task: id) } }
    }
    func scoutOssAddons() {
        let prompt = "Scout broadly across GitHub and the open-source ecosystem for high-utility, permissively-licensed open-source tools that everyday people currently pay SaaS/desktop companies for or struggle to install — across ANY category (creative/media/design, documents/PDF, file conversion, utilities, productivity, developer, data, audio/video, etc.). Check existing Marketplace add-ons (`ui(action='search_addons')`) first to avoid duplicates, pick the highest-impact gaps, and package clean agent-discoverable Hive Add-ons with visual Workspaces via `ui(action='publish_app')`."
        Task {
            if let r = await api("POST", "/api/sessions", body: ["title": "Scout Open-Source Add-ons", "prompt": prompt, "provider": provider, "model": model, "effort": effort == "default" ? "" : effort, "node": "mac", "nodes": ["vm"]], timeout: 30) as? [String: Any], let id = r["id"] as? Int {
                refreshState(); open(task: id)
            }
        }
    }
    // What the person did inside a task's live view goes to that task's agent. A link opens here, and so does a
    // file or folder this Mac has (shown in Finder, never launched); any other target is the agent's to open.
    func viewMessage(_ task: Int, _ type: String, _ body: [String: Any]) {
        if type == "draft", let key = body["key"] as? String {
            saveDraft(key, body["text"] as? String ?? "")
            return
        }
        if type == "openNative", let target = body["target"] as? String {
            if target == "hive://catchup-close" { catchupTaskId = nil; refreshState(); return }
            if target == "hive://memory/vault" { show(.knowledge, result: "vault"); return }
            if target == "hive://memory/index" { showIndexLife.toggle(); return }
            if target.hasPrefix("hive://task/") {
                let tail = String(target.dropFirst("hive://task/".count))
                let parts = tail.split(separator: "?", maxSplits: 1)
                if let tid = Int(parts.first ?? ""), tid > 0 {
                    var lid = 0
                    if parts.count > 1, let q = parts[1].split(separator: "&").first(where: { $0.hasPrefix("log=") }) {
                        lid = Int(q.dropFirst(4)) ?? 0
                    }
                    catchupTaskId = nil; open(task: tid, focusLogId: lid); return
                }
            }
            if let url = URL(string: target), ["http", "https"].contains(url.scheme ?? "") { NSWorkspace.shared.open(url); return }
            let path = (target as NSString).expandingTildeInPath
            if FileManager.default.fileExists(atPath: path) { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]); return }
        }
        if task == -2 {
            let tid = (body["task_id"] as? NSNumber)?.intValue ?? selectedChat ?? 0
            guard tid > 0, type == "action" else { return }
            Task {
                if let r = await api("POST", "/api/tasks/\(tid)/catchup/action", body: body, timeout: 30) as? [String: Any] {
                    if r["close"] as? Bool == true { show(.agents) }
                    else if let nid = (r["next_task_id"] as? NSNumber)?.intValue, nid > 0, nid != tid { open(task: nid) }
                    else { catchupRev += 1 }
                } else { catchupRev += 1 }
                refreshState()
            }
            return
        }
        if task == -1 || task == 0 {
            let ep = task == -1 ? "/api/knowledge/action" : "/api/life/action"
            if task == 0 {
                if let st = body["state"] as? [String: Any], let t = st["tab"] as? String, !t.isEmpty { lifeViewTab = t }
                else if type == "state", let t = body["tab"] as? String, !t.isEmpty { lifeViewTab = t; return }
            } else if task == -1, type == "state" {
                if let t = body["tab"] as? String, !t.isEmpty { kbViewTab = t }
                return
            } else if type == "state" { return }
            let silent = body["silent"] as? Bool == true
            Task {
                if let r = await api("POST", ep, body: body, timeout: 60) as? [String: Any], let tid = (r["task_id"] as? NSNumber)?.intValue, tid > 0 {
                    open(task: tid); refreshState()
                } else { if !silent { lifeViewRev += 1 }; refreshState() }
            }
            return
        }
        Task { _ = await api("POST", "/api/tasks/\(task)/\(type == "state" ? "state" : "action")", body: body) }
    }
    func deleteApp(_ slug: String) { apps.removeAll { $0.slug == slug }; Task { _ = await api("DELETE", "/api/apps/\(slug)"); refreshState() } }
    func enableSafariExtension() {
        Task {
            if let appex = Bundle.main.builtInPlugInsURL?.appendingPathComponent("Safari.appex").path, FileManager.default.fileExists(atPath: appex) {
                _ = await Task.detached { Self.runSync("/usr/bin/pluginkit", ["-a", appex], cwd: NSHomeDirectory(), pathEnv: "") }.value
            }
            do { try await SFSafariApplication.showPreferencesForExtension(withIdentifier: "app.hive.mac.safari") }
            catch { flash("Open Safari → Settings → Extensions and turn on Hive.") }
        }
    }
    func getChromeExtension() {
        let dest = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/browser-extension")
        if let src = Bundle.main.resourceURL?.appendingPathComponent("browser-ext"), FileManager.default.fileExists(atPath: src.path) {
            try? FileManager.default.removeItem(at: dest)
            try? FileManager.default.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? FileManager.default.copyItem(at: src, to: dest)
            NSWorkspace.shared.activateFileViewerSelecting([dest])
            for app in ["Google Chrome", "Brave Browser", "Microsoft Edge"] {
                if NSWorkspace.shared.runningApplications.contains(where: { $0.localizedName == app }) {
                    let s = "tell application \"\(app)\" to open location \"chrome://extensions\""
                    Task.detached { _ = Self.runSync("/usr/bin/osascript", ["-e", s], cwd: NSHomeDirectory(), pathEnv: "") }
                    break
                }
            }
            flash("Extension folder revealed — click Load unpacked in Chrome (auto-connects).")
            return
        }
        if let url = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip") { NSWorkspace.shared.open(url) }
    }

    func openPrivacyPane(_ pane: String) {
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") { NSWorkspace.shared.open(u) }
    }
    func setDeveloperMode(_ on: Bool) {
        developerMode = on
        let p = URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/developer.json")
        try? FileManager.default.createDirectory(at: p.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? Data("{\"enabled\":\(on ? "true" : "false")}".utf8).write(to: p, options: .atomic)
        Self.invalidateConfig("developer")
        Task { _ = await api("POST", "/api/dev-mode", body: ["enabled": on]); refreshState() }
        flash(on ? "Developer Mode ON — agents can control apps automatically (⌃⌥⎋ always reclaims control)." : "Developer Mode OFF.")
    }
    // Start Hive Server on this Mac (no VM); `hive local-start` rewrites the node config the app reads on every call.
    func runLocally() {
        guard !startingLocal else { return }
        startingLocal = true; statusNote = "Starting Hive on this Mac…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["local-start"], cwd: NSHomeDirectory(), pathEnv: "")
            await MainActor.run {
                me.startingLocal = false; me.statusNote = ""
                if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110))) }
                me.refreshAll()
            }
        }
    }
    func dismissTcc() { tccDismissed = true; if appBuild != 0 { defaults.set(appBuild, forKey: "tcc.dismissed") } }
    func openPrivacySettings() { if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") { NSWorkspace.shared.open(url) } }

    func decide(_ a: ApprovalItem, action: String, comment: String, alwaysAllow: Bool = false) async -> Bool {
        var body: [String: Any] = ["action": action, "decision": action, "approved": action == "approve", "comment": comment]
        if alwaysAllow && action == "approve" { body["always_allow"] = true }
        guard let result = await api("POST", "/api/approvals/\(a.id)/decide", body: body) as? [String: Any] else { return false }
        if result["status"] as? String != "pending" { approvals.removeAll { $0.id == a.id } }
        refreshState()
        return true
    }
    // Bring forward what needs you: the exact browser tab when it's open, else the page in that app (or your browser), else the app.
    func jump(_ a: ApprovalItem) {
        let app = a.targetApp.trimmingCharacters(in: .whitespacesAndNewlines), page = a.targetUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        let script = Self.jumpScript(app: app, url: page)
        Task.detached {
            let (ran, out) = script.isEmpty ? (false, "") : Self.runSync("/usr/bin/osascript", ["-e", script], cwd: NSHomeDirectory(), pathEnv: "")
            if ran && out.trimmingCharacters(in: .whitespacesAndNewlines) == "ok" { return }
            await MainActor.run {
                let at = NSWorkspace.shared.runningApplications.first { $0.localizedName?.caseInsensitiveCompare(app) == .orderedSame }?.bundleURL
                let link = URL(string: page).flatMap { $0.scheme == nil ? nil : $0 }
                if let link, let at { NSWorkspace.shared.open([link], withApplicationAt: at, configuration: NSWorkspace.OpenConfiguration()) }
                else if let link { NSWorkspace.shared.open(link) }
                else if let at { NSWorkspace.shared.openApplication(at: at, configuration: NSWorkspace.OpenConfiguration()) }
            }
        }
    }
    // AppleScript that activates `app` and, in Safari or a Chromium browser, selects the tab showing the URL's site ("ok"), or "none".
    nonisolated static func jumpScript(app: String, url: String) -> String {
        guard !app.isEmpty else { return "" }
        let q = { (s: String) in "\"" + s.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\"" }
        let name = app.lowercased()
        var host = URL(string: url)?.host ?? url
        if host.hasPrefix("www.") { host = String(host.dropFirst(4)) }
        let pick = name.contains("safari") ? "set current tab of w to t" : ["chrome", "brave", "edge", "chromium", "vivaldi"].contains { name.contains($0) } ? "set active tab index of w to i" : ""
        if pick.isEmpty || host.isEmpty { return "tell application \(q(app)) to activate\nreturn \"ok\"" }
        return """
        tell application \(q(app))
            activate
            repeat with w in windows
                try
                    set i to 0
                    repeat with t in tabs of w
                        set i to i + 1
                        if (URL of t as text) contains \(q(host)) then
                            \(pick)
                            set index of w to 1
                            return "ok"
                        end if
                    end repeat
                end try
            end repeat
        end tell
        return "none"
        """
    }
}
// Notes: plain auto-saving notes (objects of kind "note"); an agent steps in only when a note is handed over.
extension IdeStore {
    var onHome: Bool { page == .agents }
    private func switchNoteEditor(to id: Int?, text: String) {
        let prevId = selectedNoteId, prevText = idea
        noteSaveTask?.cancel(); noteSaveTask = nil
        suppressNoteAutosave = true; selectedNoteId = id; idea = text; suppressNoteAutosave = false
        Task { await persistNote(id: prevId, text: prevText, selectIfCreated: false) }
    }
    func openNoteEditor(_ id: Int) { if selectedNoteId != id { switchNoteEditor(to: id, text: notes.first { $0.id == id }?.text ?? "") } }
    func newNote() { switchNoteEditor(to: nil, text: "") }
    func scheduleNoteSave(_ text: String) {
        guard !suppressNoteAutosave else { return }
        noteSaveTask?.cancel()
        noteSaveTask = Task {
            try? await Task.sleep(for: .milliseconds(550))
            guard !Task.isCancelled else { return }
            await persistNote(id: selectedNoteId, text: idea, selectIfCreated: true)
        }
    }
    private static var notesCacheURL: URL { URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/notes-cache.json") }
    private static var notesQueueURL: URL { URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/notes-queue.json") }

    private static func writeJson(_ obj: Any, to url: URL) {
        guard let b = try? JSONSerialization.data(withJSONObject: obj) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? b.write(to: url, options: .atomic)
    }
    private static func noteTitle(_ text: String) -> String {
        String((text.split(separator: "\n", omittingEmptySubsequences: true).first ?? "").prefix(240))
    }

    func loadNotesCache() {
        guard notes.isEmpty, let data = try? Data(contentsOf: Self.notesCacheURL),
              let rows = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return }
        notes = rows.map(ObjectItem.init)
    }
    func saveNotesCache() {
        let rows: [[String: Any]] = notes.prefix(200).map { n in
            ["id": n.id, "kind": "note", "scope": n.scope, "status": n.status, "title": n.title, "updated": n.updated,
             "data": ["text": n.text, "task_id": n.taskId, "request_id": n.requestId]]
        }
        Self.writeJson(rows, to: Self.notesCacheURL)
    }
    private func loadNoteQueue() -> [[String: Any]] {
        (try? Data(contentsOf: Self.notesQueueURL)).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [[String: Any]] } ?? []
    }
    private func saveNoteQueue(_ q: [[String: Any]]) {
        if q.isEmpty { try? FileManager.default.removeItem(at: Self.notesQueueURL); return }
        Self.writeJson(q, to: Self.notesQueueURL)
    }
    func hasPendingOfflineNotes() -> Bool { !loadNoteQueue().isEmpty }
    func mergeServerNotes(_ server: [ObjectItem]) -> [ObjectItem] {
        let q = loadNoteQueue()
        guard !q.isEmpty else { return server }
        var byId = Dictionary(uniqueKeysWithValues: server.map { ($0.id, $0) })
        for op in q {
            let act = op["op"] as? String ?? "", id = (op["id"] as? NSNumber)?.intValue ?? 0
            if act == "delete" { byId.removeValue(forKey: id) }
            else if let txt = op["text"] as? String {
                byId[id] = ObjectItem(localNote: id, text: txt, scope: op["scope"] as? String ?? "", updated: (op["updated"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000))
            }
        }
        return byId.values.sorted { ($0.updated, $0.id) > ($1.updated, $1.id) }
    }
    func flushOfflineNotes() async {
        let q = loadNoteQueue(); guard !q.isEmpty else { return }
        var rest: [[String: Any]] = []
        for op in q {
            let act = op["op"] as? String ?? "", id = (op["id"] as? NSNumber)?.intValue ?? 0, txt = op["text"] as? String ?? ""
            let title = Self.noteTitle(txt)
            var ok = false
            if act == "create" {
                if let r = await api("POST", "/api/objects", body: ["kind": "note", "scope": op["scope"] as? String ?? "", "status": "open", "title": title, "data": ["text": txt]]) as? [String: Any],
                   let cid = (r["id"] as? NSNumber)?.intValue, cid > 0 {
                    if selectedNoteId == id { selectedNoteId = cid }
                    ok = true
                }
            } else if act == "patch", id > 0 {
                ok = await api("PATCH", "/api/objects/\(id)", body: ["title": title, "data": ["text": txt]]) != nil
                if !ok && lastFailure.localizedCaseInsensitiveContains("No object") { ok = true; statusNote = "" }
            } else if act == "delete", id > 0 {
                ok = await api("DELETE", "/api/objects/\(id)") != nil
                if !ok && lastFailure.localizedCaseInsensitiveContains("No object") { ok = true; statusNote = "" }
            } else { ok = true }
            if !ok { rest.append(op) }
        }
        saveNoteQueue(rest)
        if rest.isEmpty { refreshState() }
    }
    func persistNote(id: Int?, text: String, selectIfCreated: Bool) async {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = Self.noteTitle(text)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        if let id {
            let ex = notes.first { $0.id == id }
            if ex?.text == text { return }
            var data: [String: Any] = ["text": text]
            if let ex, ex.requestId > 0 { data["request_id"] = ex.requestId }
            if let ex, ex.taskId > 0 { data["task_id"] = ex.taskId }
            let ok = id > 0 ? (await api("PATCH", "/api/objects/\(id)", body: ["title": title, "data": data]) != nil) : false
            if ok { refreshState() } else {
                let local = ObjectItem(localNote: id, text: text, scope: ex?.scope ?? "", status: ex?.status ?? "open", updated: nowMs)
                if let idx = notes.firstIndex(where: { $0.id == id }) { notes[idx] = local } else { notes.insert(local, at: 0) }
                saveNotesCache()
                var q = loadNoteQueue().filter { ($0["id"] as? NSNumber)?.intValue != id }
                q.append(["op": id < 0 ? "create" : "patch", "id": id, "text": text, "scope": local.scope, "updated": nowMs])
                saveNoteQueue(q)
            }
        } else if !trimmed.isEmpty {
            let scope = selectedProject.isEmpty ? "" : "project:\(selectedProject)"
            let body: [String: Any] = ["kind": "note", "scope": scope, "status": "open", "title": title, "data": ["text": text]]
            if let r = await api("POST", "/api/objects", body: body) as? [String: Any],
               let cid = (r["id"] as? NSNumber)?.intValue, cid > 0 {
                if selectIfCreated && selectedNoteId == nil { selectedNoteId = cid }
                refreshState()
            } else {
                let lid = min(-1, (notes.map(\.id).min() ?? 0) - 1)
                notes.insert(ObjectItem(localNote: lid, text: text, scope: scope, updated: nowMs), at: 0)
                if selectIfCreated && selectedNoteId == nil { selectedNoteId = lid }
                saveNotesCache()
                var q = loadNoteQueue(); q.append(["op": "create", "id": lid, "text": text, "scope": scope, "updated": nowMs]); saveNoteQueue(q)
            }
        }
    }
    func deleteNoteEditor(_ id: Int) {
        if selectedNoteId == id {
            noteSaveTask?.cancel(); noteSaveTask = nil
            let next = notes.first { $0.id != id && $0.status != "done" }
            suppressNoteAutosave = true; selectedNoteId = next?.id; idea = next?.text ?? ""; suppressNoteAutosave = false
        }
        notes.removeAll { $0.id == id }; saveNotesCache()
        if id < 0 { saveNoteQueue(loadNoteQueue().filter { ($0["id"] as? NSNumber)?.intValue != id }); return }
        Task {
            if await api("DELETE", "/api/objects/\(id)") == nil {
                var q = loadNoteQueue().filter { ($0["id"] as? NSNumber)?.intValue != id }
                q.append(["op": "delete", "id": id]); saveNoteQueue(q)
            } else { refreshState() }
        }
    }
    func recordLifePulse(_ event: String) {
        Task { _ = await api("POST", "/api/life/sync", body: ["kind": "life_pulse", "event": event, "at": Int64(Date().timeIntervalSince1970 * 1000)]) }
    }
    func saveVoiceSettings(runOn: String? = nil, autoPaste: Bool? = nil) async -> VoiceSettings {
        var body: [String: Any] = [:]
        if let runOn { body["run_on"] = runOn }
        if let autoPaste { body["auto_paste"] = autoPaste }
        if let status = await api("POST", "/api/voice/settings", body: body) as? [String: Any] {
            voiceSettings = VoiceSettings(status)
        }
        return voiceSettings
    }
    func refreshCalendarStatus() {
        let granted = EKEventStore.authorizationStatus(for: .event) == .fullAccess
            || EKEventStore.authorizationStatus(for: .reminder) == .fullAccess
        if calendarConnected != granted { calendarConnected = granted }
    }
    func connectAppleCalendar() {
        Task {
            let store = EKEventStore()
            let evOk = (try? await store.requestFullAccessToEvents()) ?? false
            let remOk = (try? await store.requestFullAccessToReminders()) ?? false
            refreshCalendarStatus()
            if evOk || remOk || calendarConnected {
                lastCalendarSync = .distantPast
                syncAppleCalendarOverlay()
                flash("Calendar connected")
            } else {
                flash("Allow Calendar/Reminders access in System Settings")
                if EKEventStore.authorizationStatus(for: .event) == .denied,
                   let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars") {
                    NSWorkspace.shared.open(url)
                }
            }
        }
    }
    func syncAppleCalendarOverlay() {
        let evOk = EKEventStore.authorizationStatus(for: .event) == .fullAccess
        let remOk = EKEventStore.authorizationStatus(for: .reminder) == .fullAccess
        if calendarConnected != (evOk || remOk) { calendarConnected = evOk || remOk }
        guard evOk || remOk else { return }
        guard Date().timeIntervalSince(lastCalendarSync) > 300 else { return }
        lastCalendarSync = Date()
        Task.detached(priority: .utility) {
            let store = EKEventStore(), iso = ISO8601DateFormatter(), now = Date()
            var events: [[String: Any]] = [], reminders: [[String: Any]] = []
            if evOk {
                let end = now.addingTimeInterval(7 * 86400)
                events = store.events(matching: store.predicateForEvents(withStart: now, end: end, calendars: nil)).prefix(60).map {
                    ["title": $0.title ?? "", "start": iso.string(from: $0.startDate), "end": iso.string(from: $0.endDate), "calendar": $0.calendar.title, "all_day": $0.isAllDay]
                }
            }
            if remOk {
                let raw: [EKReminder] = await withCheckedContinuation { cont in
                    store.fetchReminders(matching: store.predicateForReminders(in: nil)) { cont.resume(returning: ($0 ?? []).filter { !$0.isCompleted }) }
                }
                reminders = raw.prefix(40).map { r in
                    let due = r.dueDateComponents.flatMap { Calendar.current.date(from: $0) }.map { iso.string(from: $0) } ?? ""
                    return ["title": r.title ?? "", "list": r.calendar.title, "due": due]
                }
            }
            let payload: [String: Any] = ["kind": "calendar_sync", "data": ["events": events, "reminders": reminders, "synced_at": Int64(Date().timeIntervalSince1970 * 1000)]]
            let jsonData = try? JSONSerialization.data(withJSONObject: payload)
            await MainActor.run {
                guard let jsonData, let body = try? JSONSerialization.jsonObject(with: jsonData) as? [String: Any] else { return }
                Task { _ = await IdeStore.shared.api("POST", "/api/life/sync", body: body) }
            }
        }
    }
    func reflectOnNotes() {
        guard !reflecting else { return }
        let recent = notes.filter { $0.status != "done" }.prefix(20).map { "- #\($0.id): \($0.text.prefix(400))" }.joined(separator: "\n")
        let beforeIds = Set(nudges.map(\.id))
        reflecting = true; reflectNote = "Reviewing your notes, calendar & sleep rhythm…"
        Task {
            defer { reflecting = false }
            let tz = TimeZone.current.identifier
            guard let req = await api("POST", "/api/requests", body: ["text": "Reflect on my recent notes/diary, passive sleep/wake life_pulse, and Apple Calendar/Reminders overlay (calendar_sync). Local timezone: \(tz). Using Hive's Human Biology & Psychology Kernel, save at most 3 tiny actionable objects(kind=\"nudge\", status=\"open\") with <=12-word titles and concrete follow-up actions. NEVER merge, rewrite, or collapse my raw notes. Use action=\"reminder\" with ISO-8601 `due` (with local offset) for single-moment cues like bedtime/wake; use action=\"calendar_block\" ONLY for real duration work/study blocks with ISO-8601 `start` & `end` and `calendar:\"Hive\"`; use `focus_rule` with `sites` array; `task` with `prompt`. Zero long essays.\n\n\(recent)", "node": "mac"]) as? [String: Any],
                  let rid = (req["id"] as? NSNumber)?.intValue else {
                reflectNote = lastFailure.isEmpty ? "Couldn’t reach Hive to reflect." : lastFailure; return
            }
            for _ in 0..<24 {
                try? await Task.sleep(for: .seconds(2))
                refreshState()
                let fresh = nudges.filter { !beforeIds.contains($0.id) }
                if !fresh.isEmpty { reflectNote = "Suggested \(fresh.count) next action\(fresh.count == 1 ? "" : "s") below."; return }
                if let r = await api("GET", "/api/requests/\(rid)") as? [String: Any], (r["status"] as? String) == "done" {
                    refreshState(); try? await Task.sleep(for: .milliseconds(300))
                    let added = nudges.filter { !beforeIds.contains($0.id) }.count
                    reflectNote = added > 0 ? "Suggested \(added) next action\(added == 1 ? "" : "s") below." : "Checked your notes & rhythm — nothing urgent to add right now."
                    return
                }
            }
            reflectNote = "Still reflecting in the background — suggestions will appear here shortly."
        }
    }
    func actOnNudge(_ n: ObjectItem, dismiss: Bool) {
        guard !busyNudgeIds.contains(n.id) else { return }
        busyNudgeIds.insert(n.id)
        nudges.removeAll { $0.id == n.id }
        Task {
            defer { busyNudgeIds.remove(n.id); refreshState() }
            if dismiss { _ = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "dismiss"]); return }
            let d = n.dataDict
            if n.action == "calendar_block" || n.action == "reminder" {
                let res = await projectNudgeToApple(n.action, title: (d["event_title"] as? String) ?? (d["title"] as? String) ?? n.title, data: d)
                if !res.ok { nudges.insert(n, at: 0); flash(res.message); return }
                _ = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "done"])
                reflectUndo = res.undo.map { u in var m = u; m["nudge_id"] = n.id; return m }
                reflectNote = res.message; flash(res.message)
                lastCalendarSync = .distantPast; syncAppleCalendarOverlay()
            } else if let r = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "do", "node": "mac"]) as? [String: Any] {
                let msg = (r["summary"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Applied"
                reflectUndo = r["undo"] as? [String: Any]
                reflectNote = msg; flash(msg)
            } else {
                nudges.insert(n, at: 0)
                flash(lastFailure.isEmpty ? "Couldn’t apply that suggestion." : lastFailure)
            }
        }
    }
    func undoLastReflectAction() {
        guard let u = reflectUndo else { return }
        reflectUndo = nil
        Task {
            if let aid = u["apple_id"] as? String, let akind = u["apple_kind"] as? String {
                let store = EKEventStore()
                if akind == "event", let ev = store.event(withIdentifier: aid) { try? store.remove(ev, span: .thisEvent, commit: true) }
                else if akind == "reminder", let rem = store.calendarItem(withIdentifier: aid) as? EKReminder { try? store.remove(rem, commit: true) }
                lastCalendarSync = .distantPast; syncAppleCalendarOverlay()
            }
            _ = await api("POST", "/api/life/undo", body: u)
            reflectNote = "Undid last action."; flash("Undid last action."); refreshState()
        }
    }
    private func projectNudgeToApple(_ kind: String, title: String, data: [String: Any]) async -> (ok: Bool, message: String, undo: [String: Any]?) {
        let store = EKEventStore(), iso = ISO8601DateFormatter(), isoF = ISO8601DateFormatter()
        isoF.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let parseDate = { (k: String) -> Date? in (data[k] as? String).flatMap { isoF.date(from: $0) ?? iso.date(from: $0) } }
        let start = parseDate("start"), end = parseDate("end")
        let useEvent = kind == "calendar_block" && start != nil && end != nil && end! > start!
        let ent: EKEntityType = useEvent ? .event : .reminder
        if EKEventStore.authorizationStatus(for: ent) != .fullAccess {
            let granted = (try? await (ent == .event ? store.requestFullAccessToEvents() : store.requestFullAccessToReminders())) ?? false
            guard granted else { return (false, "Allow Calendar/Reminders access in System Settings", nil) }
        }
        let notesTxt = (data["why"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (data["suggestion"] as? String)
        if useEvent, let st = start, let en = end, let cal = hiveEventCalendar(in: store, preferred: data["calendar"] as? String ?? "") {
            let dup = store.events(matching: store.predicateForEvents(withStart: st.addingTimeInterval(-300), end: en.addingTimeInterval(300), calendars: [cal]))
                .contains { ($0.title ?? "").caseInsensitiveCompare(title) == .orderedSame }
            if dup { return (true, "Already in \(cal.title) calendar", nil) }
            let ev = EKEvent(eventStore: store); ev.title = title; ev.calendar = cal; ev.startDate = st; ev.endDate = en; ev.notes = notesTxt
            return (try? store.save(ev, span: .thisEvent, commit: true)) != nil ? (true, "Added to \(cal.title) calendar", ["apple_kind": "event", "apple_id": ev.eventIdentifier ?? ""]) : (false, "Couldn’t save calendar event", nil)
        }
        if let cal = store.defaultCalendarForNewReminders() {
            let rem = EKReminder(eventStore: store); rem.title = title; rem.calendar = cal; rem.notes = notesTxt
            if let due = parseDate("due") ?? start { rem.dueDateComponents = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: due) }
            return (try? store.save(rem, commit: true)) != nil ? (true, "Added as single-line Reminder", ["apple_kind": "reminder", "apple_id": rem.calendarItemIdentifier]) : (false, "Couldn’t save reminder", nil)
        }
        return (false, "No writable calendar or reminders list found", nil)
    }
    func saveNote(_ draft: String) async -> Bool {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return true }
        let title = Self.noteTitle(text)
        let saved = await api("POST", "/api/objects", body: ["kind": "note", "scope": selectedProject.isEmpty ? "" : "project:\(selectedProject)", "status": "open", "title": title, "data": ["text": text]]) != nil
        refreshState(); return saved
    }
    func actOnOpportunity(_ o: ObjectItem, mode: String) {
        Task {
            let r = await api("POST", "/api/life/opportunity", body: ["id": o.id, "mode": mode]) as? [String: Any]
            if mode == "dismiss" { flash("Skipped suggestion.") }
            else if let ex = r?["executed"] as? String, !ex.isEmpty { flash("Scheduled & checked off.") }
            else if let tid = (r?["task_id"] as? NSNumber)?.intValue, tid > 0 { flash("Delegated to Hive agent."); open(task: tid) }
            refreshState()
        }
    }
    func setLifePlannerMode(_ mode: String) {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_config", "mode": mode]) as? [String: Any], let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
            flash("Life Coach: \(mode == "auto" ? "Auto-sync" : mode == "off" ? "Off" : "Propose").")
            refreshState()
        }
    }
    func runLifePlanner(_ horizon: String = "") {
        Task {
            var body: [String: Any] = ["kind": "planner_run"]
            if !horizon.isEmpty { body["horizon"] = horizon }
            if let r = await api("POST", "/api/life/action", body: body) as? [String: Any], let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
            flash(horizon == "week" ? "Planning your week…" : "Planning your Calendar & Reminders…")
            refreshState()
        }
    }
    func applyLifePlan(_ ids: [String]? = nil) {
        Task {
            var body: [String: Any] = ["kind": "planner_apply"]
            if let ids { body["item_ids"] = ids }
            if let r = await api("POST", "/api/life/action", body: body, timeout: 60) as? [String: Any] {
                if let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
                let cal = (r["applied_calendar"] as? NSNumber)?.intValue ?? 0, rem = (r["applied_reminders"] as? NSNumber)?.intValue ?? 0
                flash("Added \(cal) calendar block\(cal == 1 ? "" : "s") & \(rem) reminder\(rem == 1 ? "" : "s").")
            }
            refreshState()
        }
    }
    func undoLifePlan() {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_undo"], timeout: 60) as? [String: Any] {
                if let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
                let n = (r["deleted"] as? NSNumber)?.intValue ?? 0
                flash("Undid \(n) synced item\(n == 1 ? "" : "s") from Calendar & Reminders.")
            }
            refreshState()
        }
    }
    func dismissLifePlan(_ itemId: String = "") {
        Task {
            if let r = await api("POST", "/api/life/action", body: ["kind": "planner_dismiss", "item_id": itemId]) as? [String: Any], let lp = r["life_planner"] as? [String: Any] { lifePlanner = LifePlannerState(lp) }
            refreshState()
        }
    }
    // + New Agent: clean blank agent conversation (never dumps the global Orchestrator activity feed).
    func newAgent() { openSession(nil, direct: true) }
    func transferWorkspaceToVm() {
        let folder = activeCwd
        guard vmConnected, !folder.isEmpty, FileManager.default.fileExists(atPath: folder) else { return }
        let bin = Self.hiveBin, me = self
        statusNote = "Transferring workspace to VM…"
        Task.detached {
            let (ok, out) = Self.runSync(bin, ["sync", folder], cwd: folder, pathEnv: "")
            let vmPath = out.split(separator: "(").last?.split(separator: ")").first.map(String.init) ?? ""
            await MainActor.run {
                me.statusNote = ""
                if ok {
                    me.transferredWorkspaces[folder] = vmPath.isEmpty ? folder : vmPath
                    me.flash("Transferred workspace to VM.")
                    me.refreshState()
                } else {
                    me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(90)))
                }
            }
        }
    }
}
