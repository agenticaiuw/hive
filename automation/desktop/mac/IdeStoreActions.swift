import AppKit
import EventKit
import Foundation
import SafariServices
import SwiftUI
import UniformTypeIdentifiers
// MARK: - Store Actions
extension IdeStore {
    // Moving between chats and pages.
    func openHive() { openSession(nil) }
    func open(task id: Int) { openSession(id) }
    private func openSession(_ id: Int?, project: String = "", path: String = "", direct fresh: Bool = false) {
        page = .chat; selectedChat = id
        selectedProject = local?.task.project ?? project; attachedPath = local?.folder ?? path
        runTarget = attachedPath.isEmpty ? "all" : "local"
        showRight = false; showTerm = false; rightTab = 0; selectedChange = nil; selectedFile = nil
        gitChanges = []; diffText = ""; gitBranch = ""; files = []; termLog = ""; termInput = ""; commitMsg = ""
        resetRemoteChat(); direct = fresh || (id == nil && inFolder); dashboard = !fresh && !inFolder
        if let local { provider = local.provider; log = local.entries; latestRowId = log.count }
        if inFolder {
            if provider.isEmpty { provider = providers.first { localExecutable($0.id) != nil }?.id ?? "" }
            refreshWorkspace()
        }
        refreshChat()
    }
    // A note in the top bar that clears itself.
    func flash(_ text: String) {
        statusNote = text
        Task { try? await Task.sleep(nanoseconds: 8_000_000_000); if statusNote == text { statusNote = "" } }
    }
    func newChat() { openHive() }
    func toggleChanges() { showRight.toggle(); if showRight { rightTab = 0; refreshWorkspace() } }
    func show(_ p: Page, result: String = "") { searchResult = result; page = p; refreshState() }
    static func ago(_ now: Int64, _ at: Int64) -> String {
        let m = (now - at) / 60_000
        return at <= 0 ? "" : m < 1 ? "now" : m < 60 ? "\(m)m" : m < 1440 ? "\(m / 60)h" : "\(m / 1440)d"
    }

    func refreshWorkspace(force: Bool = true) {
        guard inFolder, FileManager.default.fileExists(atPath: activeCwd), !pollingWorkspace else { return }
        if !force, Date().timeIntervalSince(lastWorkspaceRefresh) < (showRight || local?.process != nil ? 9 : 15) { return }
        pollingWorkspace = true; lastWorkspaceRefresh = Date()
        let cwd = activeCwd, pe = loginPath, sel = selectedChange, needFiles = force || files.isEmpty || rightTab == 1, me = self
        Task.detached {
            let git = Self.findCli("git", pathEnv: pe) ?? "/usr/bin/git"
            let (gitOk, stOut) = Self.runSync(git, ["status", "--porcelain=v1", "-b"], cwd: cwd, pathEnv: pe)
            var br = ""; var ch: [(String, String)] = []
            if gitOk {
                for l in stOut.split(separator: "\n") {
                    if l.hasPrefix("## ") { br = String(l.dropFirst(3)).components(separatedBy: "...").first ?? "" }
                    else if l.count >= 4 { ch.append((String(l.prefix(2)).trimmingCharacters(in: .whitespaces), String(l.dropFirst(3)).trimmingCharacters(in: .whitespaces))) }
                }
            }
            let diff: String = {
                if let sel {
                    if gitOk {
                        let (ok, d) = Self.runSync(git, ["diff", "--no-color", "HEAD", "--", sel], cwd: cwd, pathEnv: pe)
                        if ok && !d.isEmpty { return String(d.prefix(100_000)) }
                    }
                    return (try? String(contentsOfFile: (cwd as NSString).appendingPathComponent(sel), encoding: .utf8))?.split(separator: "\n", omittingEmptySubsequences: false).prefix(250).map { "+ \($0)" }.joined(separator: "\n") ?? ""
                }
                return (!gitOk || ch.isEmpty) ? "" : String(Self.runSync(git, ["diff", "--no-color"], cwd: cwd, pathEnv: pe).1.prefix(100_000))
            }()
            let fFl: [String]? = {
                guard needFiles else { return nil }
                let (ok, ls) = Self.runSync(git, ["ls-files", "--cached", "--others", "--exclude-standard"], cwd: cwd, pathEnv: pe)
                if ok { return ls.split(separator: "\n").prefix(300).map(String.init) }
                return Self.runSync("/usr/bin/find", [".", "-maxdepth", "3", "-not", "-path", "*/.*", "-not", "-path", "./target/*"], cwd: cwd, pathEnv: pe).1.split(separator: "\n").prefix(300).map { $0.hasPrefix("./") ? String($0.dropFirst(2)) : String($0) }
            }()
            let (fBr, fCh) = (br, ch)
            await MainActor.run {
                me.pollingWorkspace = false
                guard me.inFolder, me.activeCwd == cwd, me.selectedChange == sel else { return }
                if !fCh.isEmpty && (!me.gitChanges.elementsEqual(fCh, by: ==) || me.diffText != diff) { me.showRight = true; me.rightTab = 0 }
                me.gitBranch = fBr; me.gitChanges = fCh; me.diffText = diff; if let fFl { me.files = fFl }
            }
        }
    }

    func openFile(_ rel: String) {
        selectedFile = rel
        let full = (activeCwd as NSString).appendingPathComponent(rel), me = self
        Task.detached {
            let text = (try? String(contentsOfFile: full, encoding: .utf8)).map { String($0.prefix(60_000)) } ?? "(unreadable)"
            await MainActor.run { if me.selectedFile == rel { me.filePreview = text } }
        }
    }

    func addProjectFolder() {
        let panel = NSOpenPanel(); panel.canChooseDirectories = true; panel.canChooseFiles = false; panel.prompt = "Attach"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let slug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        openSession(nil, project: slug, path: url.path)
    }

    func runGit(_ op: String, arg: String = "", create: Bool = false) {
        let q = { (x: String) in "'\(x.replacingOccurrences(of: "'", with: "'\\''"))'" }
        let cmd: String? = switch op {
        case "commit": arg.isEmpty ? nil : "git add -A && git commit -m \(q(arg))"
        case "push": "git push"; case "pull": "git pull --rebase"; case "pr": "gh pr create --draft --fill"
        case "revert": arg.isEmpty ? nil : "git checkout -- \(q(arg)) 2>/dev/null || rm -f \(q(arg))"
        case "checkout": arg.isEmpty ? nil : "git checkout \(create ? "-b " : "")\(q(arg))"
        default: nil
        }
        guard let cmd else { return }
        let cwd = activeCwd, pe = loginPath, me = self; statusNote = "\(op)…"
        Task.detached {
            let (ok, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.statusNote = ""; if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(90))) }; me.refreshWorkspace() }
        }
    }

    func runTerminalCommand() {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; if cmd == "clear" { termLog = ""; return }
        termLog += "$ \(cmd)\n"
        let cwd = activeCwd, pe = loginPath, me = self
        Task.detached {
            let (_, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.termLog += out + (out.hasSuffix("\n") ? "" : "\n"); me.refreshWorkspace() }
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
        let thread = local ?? LocalSession(TaskItem(id: id, title: String(text.prefix(90)), status: "working", project: selectedProject, need: "", updated: 0, mode: "direct"), folder: folder, provider: provider)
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
                    let netFail = thread.entries.suffix(12).contains { e in
                        let t = e.text.lowercased()
                        return t.contains("error sending request") || t.contains("workspace routing discovery failed") || t.contains("connection reset")
                    }
                    thread.task.progress = netFail
                        ? "\(thread.provider.capitalized) couldn't reach its servers from this Wi-Fi. Switch to Antigravity, use another network, or run on your VM."
                        : "CLI exited with status \(process.terminationStatus)."
                    thread.append("hive", thread.task.progress)
                }
            }
            thread.task.updated = Int64(Date().timeIntervalSince1970 * 1000)
            displayLocal(thread)
            if local === thread { refreshWorkspace() }
        }
        return true
    }

    private func localExecutable(_ provider: String) -> String? {
        let name = provider == "antigravity" ? "agy" : provider
        return ["codex", "claude", "agy"].contains(name) ? Self.findCli(name, pathEnv: loginPath) : nil
    }
    func send(_ draft: String, files: [URL]) async -> Bool {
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
            let bodyText = m == "plan" ? "[PLAN MODE: outline a plan and wait before editing]\n\(text)" : text
            statusNote = ""
            let ok = if let tid { await api("POST", "/api/tasks/\(tid)/message", body: ["text": bodyText], timeout: 30) }
                     else if fresh { await api("POST", "/api/sessions", body: ["prompt": bodyText, "folder": sessionFolder, "project": folder.isEmpty ? "" : proj, "provider": prov, "model": mod, "effort": eff, "node": "mac", "edit_on_device": onMac, "workspace_transferred": transferredPath != nil, "nodes": onMac ? ["vm", "mac"] : ["vm"]], timeout: 30) }
                     else { await api("POST", "/api/requests", body: ["text": bodyText, "node": "mac", "context": ["project": proj, "folder": cwd, "mode": m, "effort": eff, "provider": prov, "model": mod]], timeout: 30) }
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
            if effort != "default" { a += ["--effort", effort] }
            if let s = sid { a += ["--resume", s] }
            return a
        default:
            var a = ["--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if !model.isEmpty { a += ["--model", model] }
            if effort != "default" { a += ["--effort", effort] }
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
    func dismissIntentAudit() { intentAuditFindings = nil }
    func runIntentAudit() {
        guard !auditingIntent else { return }; auditingIntent = true
        Task {
            defer { auditingIntent = false }
            guard let audit = await api("POST", "/api/audit/intent", body: [:], timeout: 30) as? [String: Any] else { return }
            let folder = audit["folder"] as? String ?? ""
            let scope = folder.isEmpty ? "" : "folder:\(folder)"
            intentAuditFindings = (audit["findings"] as? [[String: Any]] ?? []).map { item in
                IntentAuditFinding(kind: item["kind"] as? String ?? "finding", path: item["path"] as? String ?? "",
                                   line: (item["line"] as? NSNumber)?.intValue ?? 0, detail: item["detail"] as? String ?? "",
                                   ruleId: (item["rule_id"] as? NSNumber)?.intValue ?? 0, scope: scope)
            }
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
    func settleTask(_ id: Int) {
        Task {
            _ = await api("POST", "/api/tasks/\(id)/end", body: ["done": true, "outcome": "Closed from Board"])
            refreshState()
        }
    }
    func dropSelectedTask() {
        if let local {
            local.task.status = "dropped"
            if let p = local.process, p.isRunning { p.terminate() }
            openHive(); return
        }
        guard let tid = selectedChat, tid > 0 else { return }
        Task { _ = await api("POST", "/api/tasks/\(tid)/drop"); refreshState() }
    }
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
    func reinstallServer() {
        guard !reinstalling else { return }
        reinstalling = true; reinstallResult = ""; reinstallFailed = false; statusNote = "Updating Hive Server…"
        Task {
            defer { reinstalling = false }
            if let r = await api("POST", "/api/reinstall", body: ["pull": true], timeout: 600) as? [String: Any] {
                let msg = (r["message"] as? String) ?? (r["text"] as? String) ?? ""
                let from = r["previous"] as? String ?? "", to = r["commit"] as? String ?? ""
                // One line for the card: the commit now running, and whether main moved (or why the server didn't pull).
                let kept = msg.range(of: #"\(kept local branch [^)]*\)"#, options: .regularExpression).map { String(msg[$0]) }
                let waits = msg.contains("restart right after")   // an Orchestrator reply is in flight; the server restarts after it
                let how = kept ?? (from.isEmpty || to.isEmpty ? "" : from == to ? "(already on latest main)" : "(updated from \(from.prefix(7)))")
                reinstallResult = [(waits ? "Updated server" : "Updated & restarted server") + (to.isEmpty ? "" : " at \(to.prefix(7))"), how,
                                   waits ? "· restarts once the current reply is saved" : ""].filter { !$0.isEmpty }.joined(separator: " ")
                flash(reinstallResult)   // the change list shows under the button
                showBuild(!from.isEmpty && from != to ? "What changed · \(from) → \(to)" : "Latest in this build · \(to)", r)
            } else {
                // The server's own error; a long test or build log keeps its first line and the last few, where cargo says what broke.
                let lines = lastFailure.split(separator: "\n", omittingEmptySubsequences: true).map(String.init)
                reinstallFailed = true
                reinstallResult = lines.isEmpty ? "Server update failed or server unreachable."
                    : lines.count == 1 ? "Server update failed: \(lines[0])"
                    : (lines.count > 6 ? [lines[0], "…"] + lines.suffix(4) : lines).joined(separator: "\n")
                if statusNote == "Updating Hive Server…" { flash("Server update failed or server unreachable.") }
            }
        }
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
    // What the person did inside a task's live view goes to that task's agent. A link opens here, and so does a
    // file or folder this Mac has (shown in Finder, never launched); any other target is the agent's to open.
    func viewMessage(_ task: Int, _ type: String, _ body: [String: Any]) {
        if type == "openNative", let target = body["target"] as? String {
            if let url = URL(string: target), ["http", "https"].contains(url.scheme ?? "") { NSWorkspace.shared.open(url); return }
            let path = (target as NSString).expandingTildeInPath
            if FileManager.default.fileExists(atPath: path) { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)]); return }
        }
        Task { _ = await api("POST", "/api/tasks/\(task)/\(type == "state" ? "state" : "action")", body: body) }
    }
    func deleteApp(_ slug: String) { apps.removeAll { $0.slug == slug }; Task { _ = await api("DELETE", "/api/apps/\(slug)"); refreshState() } }
    func deleteObject(_ id: Int) { objects.removeAll { $0.id == id }; notes.removeAll { $0.id == id }; Task { _ = await api("DELETE", "/api/objects/\(id)"); refreshState() } }
    func openObjectView(_ id: Int) { if let url = URL(string: "http://127.0.0.1:8791/api/objects/\(id)/view") { NSWorkspace.shared.open(url) } }
    func enableSafariExtension() {
        Task {
            do { try await SFSafariApplication.showPreferencesForExtension(withIdentifier: "app.hive.mac.safari") }
            catch { flash("Open Safari → Settings → Extensions and turn on Hive.") }
        }
    }
    func getChromeExtension() { if let url = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Browser.zip") { NSWorkspace.shared.open(url) } }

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
    var onHome: Bool { page == .chat && dashboard && selectedChat == nil && !inFolder }
    func openNoteEditor(_ id: Int) {
        guard selectedNoteId != id else { return }
        let prevId = selectedNoteId, prevText = idea
        noteSaveTask?.cancel(); noteSaveTask = nil
        suppressNoteAutosave = true
        selectedNoteId = id
        idea = notes.first { $0.id == id }?.text ?? ""
        suppressNoteAutosave = false
        Task { await persistNote(id: prevId, text: prevText, selectIfCreated: false) }
    }
    func newNote() {
        let prevId = selectedNoteId, prevText = idea
        noteSaveTask?.cancel(); noteSaveTask = nil
        suppressNoteAutosave = true
        selectedNoteId = nil
        idea = ""
        suppressNoteAutosave = false
        Task { await persistNote(id: prevId, text: prevText, selectIfCreated: false) }
    }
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
            } else if act == "delete", id > 0 {
                ok = await api("DELETE", "/api/objects/\(id)") != nil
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
        let recent = notes.filter { $0.status != "done" }.prefix(20).map { "- #\($0.id): \($0.text.prefix(400))" }.joined(separator: "\n")
        Task {
            _ = await api("POST", "/api/requests", body: ["text": "Reflect on my recent notes/diary, passive sleep/wake life_pulse, and Apple Calendar/Reminders overlay (calendar_sync). Using Hive's Human Biology & Psychology Kernel, save at most 3 tiny actionable objects(kind=\"nudge\", status=\"open\") with <=12-word titles and concrete follow-up actions (calendar_block, reminder, focus_rule, task, or collapse_notes). Zero long essays.\n\n\(recent)", "node": "mac"])
            flash("Reflecting on your notes & rhythm…")
        }
    }
    func actOnNudge(_ n: ObjectItem, dismiss: Bool) {
        nudges.removeAll { $0.id == n.id }
        Task {
            if dismiss { _ = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "dismiss"]); refreshState(); return }
            let d = n.dataDict
            if n.action == "calendar_block" || n.action == "reminder" {
                let ok = await projectNudgeToApple(n.action, title: (d["event_title"] as? String) ?? n.title, data: d)
                if !ok { flash("Allow Calendar/Reminders access in System Settings"); refreshState(); return }
                _ = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "done"])
                flash(n.action == "calendar_block" ? "Scheduled in Apple Calendar" : "Added to Apple Reminders")
                lastCalendarSync = .distantPast; syncAppleCalendarOverlay()
            } else {
                _ = await api("POST", "/api/life/act", body: ["id": n.id, "mode": "do", "node": "mac"])
                flash("Done")
            }
            refreshState()
        }
    }
    private func projectNudgeToApple(_ kind: String, title: String, data: [String: Any]) async -> Bool {
        let store = EKEventStore(), ent: EKEntityType = kind == "calendar_block" ? .event : .reminder
        if EKEventStore.authorizationStatus(for: ent) != .fullAccess {
            let granted = (try? await (ent == .event ? store.requestFullAccessToEvents() : store.requestFullAccessToReminders())) ?? false
            guard granted else { return false }
        }
        let iso = ISO8601DateFormatter()
        if kind == "calendar_block", let cal = store.defaultCalendarForNewEvents {
            let ev = EKEvent(eventStore: store); ev.title = title; ev.calendar = cal
            let st = (data["start"] as? String).flatMap { iso.date(from: $0) } ?? Date().addingTimeInterval(3600)
            let en = (data["end"] as? String).flatMap { iso.date(from: $0) } ?? st.addingTimeInterval(3600)
            ev.startDate = st; ev.endDate = en; ev.notes = data["why"] as? String
            return (try? store.save(ev, span: .thisEvent, commit: true)) != nil
        } else if let cal = store.defaultCalendarForNewReminders() {
            let rem = EKReminder(eventStore: store); rem.title = title; rem.calendar = cal; rem.notes = data["why"] as? String
            if let due = (data["due"] as? String).flatMap({ iso.date(from: $0) }) { rem.dueDateComponents = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: due) }
            return (try? store.save(rem, commit: true)) != nil
        }
        return false
    }
    func handActiveNote() {
        Task {
            noteSaveTask?.cancel(); noteSaveTask = nil
            await persistNote(id: selectedNoteId, text: idea, selectIfCreated: true)
            if let id = selectedNoteId, let n = notes.first(where: { $0.id == id }) { handNote(n) }
            else if let id = selectedNoteId, !idea.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                if let r = await api("POST", "/api/requests", body: ["text": idea, "node": "mac", "context": ["project": selectedProject]]) as? [String: Any] {
                    _ = await api("PATCH", "/api/objects/\(id)", body: ["status": "handed", "data": ["text": idea, "request_id": r["id"] ?? 0]])
                    refreshState()
                }
            }
        }
    }
    func saveNote(_ draft: String) async -> Bool {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return true }
        let title = Self.noteTitle(text)
        let saved = await api("POST", "/api/objects", body: ["kind": "note", "scope": selectedProject.isEmpty ? "" : "project:\(selectedProject)", "status": "open", "title": title, "data": ["text": text]]) != nil
        refreshState(); return saved
    }
    func setNote(_ n: ObjectItem, status: String? = nil, data: [String: Any]? = nil) async {
        var body: [String: Any] = [:]; body["status"] = status; body["data"] = data
        _ = await api("PATCH", "/api/objects/\(n.id)", body: body); refreshState()
    }
    func handNote(_ n: ObjectItem) {
        Task {
            let project = n.scope.hasPrefix("project:") ? String(n.scope.dropFirst(8)) : ""
            guard let r = await api("POST", "/api/requests", body: ["text": n.text, "node": "mac", "context": ["project": project]]) as? [String: Any] else { return }
            await setNote(n, status: "handed", data: ["text": n.text, "request_id": r["id"] ?? 0])
        }
    }
    // A handed note opens its agent; until Hive has made the task, the Orchestrator's Activity shows it being picked up.
    func openNote(_ n: ObjectItem) {
        Task {
            var tid = n.taskId
            if tid == 0, n.requestId > 0, let r = await api("GET", "/api/requests/\(n.requestId)") as? [String: Any],
               let id = ((r["tasks"] as? [[String: Any]])?.first?["id"] as? NSNumber)?.intValue {
                tid = id
                await setNote(n, data: ["text": n.text, "request_id": n.requestId, "task_id": id])
            }
            if tid > 0 { open(task: tid) } else { openHive(); dashboard = false }
        }
    }
    func organizeNotes() {
        let open = notes.filter { $0.status == "open" }
        let list = open.map { "- #\($0.id) \($0.text)" }.joined(separator: "\n")
        Task {
            _ = await api("POST", "/api/requests", body: ["text": "Organize my Idea Space: cluster these \(open.count) open notes (Hive objects of kind \"note\"), surface connections between them, and save the result as clean structured objects. Keep my original notes.\n\n\(list)", "node": "mac"])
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
