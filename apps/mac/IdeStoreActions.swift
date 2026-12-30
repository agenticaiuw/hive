import AppKit
import Foundation

// MARK: - Native Host Store Actions (Approvals, Server Connection, URLs, Attachments, Autopilot)

extension IdeStore {
    nonisolated static func canonicalProjectSlug(_ raw: String, projects: [ProjectItem]) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), low = t.lowercased()
        if t.isEmpty || ["general", "_general", "scratch"].contains(low) { return "" }
        let normPath = t.replacingOccurrences(of: "\\", with: "/").trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        for p in projects where !p.slug.isEmpty {
            if low == p.slug.lowercased() || (!p.title.isEmpty && low == p.title.lowercased()) { return p.slug }
            for cand in [p.path, p.vmPath] where !cand.isEmpty {
                let np = cand.replacingOccurrences(of: "\\", with: "/").trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
                if normPath == np || normPath.hasPrefix(np + "/") { return p.slug }
            }
        }
        return t
    }

    nonisolated static func projectLabel(for slug: String, projects: [ProjectItem]) -> String {
        let clean = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        if let hit = projects.first(where: { $0.slug.caseInsensitiveCompare(clean) == .orderedSame }), !hit.title.isEmpty { return hit.title }
        if clean.contains("/") || clean.contains("\\") { return (clean as NSString).lastPathComponent }
        return clean
    }

    nonisolated static func cleanTaskTitle(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        for prefix in ["[done] ", "[blocked] ", "[working] ", "[needs] ", "[open] "] {
            if s.lowercased().hasPrefix(prefix) { s = String(s.dropFirst(prefix.count)).trimmingCharacters(in: .whitespacesAndNewlines); break }
        }
        return s
    }

    func flash(_ text: String) {
        statusNote = text
        Task { try? await Task.sleep(nanoseconds: 8_000_000_000); if statusNote == text { statusNote = "" } }
    }

    nonisolated static func parseHiveTaskTarget(_ raw: String) -> (taskId: Int, logId: Int)? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), low = t.lowercased()
        let prefixLen: Int
        if low.hasPrefix("hive://task/") { prefixLen = "hive://task/".count }
        else if low.hasPrefix("hive://tasks/") { prefixLen = "hive://tasks/".count }
        else { return nil }
        let tail = String(t.dropFirst(prefixLen))
        let noFrag = String(tail.split(separator: "#", maxSplits: 1).first ?? tail[...])
        let parts = noFrag.split(separator: "?", maxSplits: 1)
        let idStr = String(parts.first ?? "").trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let tid = Int(idStr), tid > 0 else { return nil }
        var lid = 0
        if parts.count > 1, let q = parts[1].split(separator: "&").first(where: { $0.lowercased().hasPrefix("log=") }) {
            lid = max(0, Int(q.dropFirst(4)) ?? 0)
        }
        return (tid, lid)
    }

    nonisolated static func parseHiveDeepLinkPayload(_ raw: String) -> [String: Any]? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.lowercased().hasPrefix("hive://"), trimmed.count > 7 else { return nil }
        if let url = URL(string: trimmed), let payload = AppDelegate.deepLinkPayload(for: url) {
            return payload
        }
        var payload: [String: Any] = ["url": trimmed]
        if let parsed = parseHiveTaskTarget(trimmed) {
            payload["taskId"] = parsed.taskId
            if parsed.logId > 0 { payload["logId"] = parsed.logId }
            return payload
        }
        let rest = String(trimmed.dropFirst(7)).split(separator: "#", maxSplits: 1).first.map(String.init) ?? ""
        let pathPart = rest.split(separator: "?", maxSplits: 1).first.map(String.init) ?? ""
        let parts = pathPart.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        let host = (parts.first.map(String.init) ?? "").lowercased()
        let segs = parts.count > 1 ? parts[1].split(separator: "/").map { String($0).removingPercentEncoding ?? String($0) } : []
        if host == "task-view", let tid = segs.first.flatMap(Int.init), tid > 0 {
            payload["taskId"] = tid
        } else if (host == "project" || host == "projects"), let slug = segs.first, !slug.isEmpty {
            payload["project"] = slug
        } else if host == "subagent" || host == "subagents" {
            payload["route"] = "home"
            if let sid = segs.first.flatMap(Int.init), sid > 0 { payload["subagentId"] = sid }
        } else if ["settings", "rule", "rules", "memory", "memories", "object", "objects", "bug_class", "bug-class", "device", "devices", "node", "nodes", "vault", "credential", "credentials"].contains(host) {
            payload["route"] = "settings"
        } else if host == "knowledge" {
            payload["route"] = "knowledge"
        } else if host == "addons" || host == "addon" || host == "apps" || host == "app" {
            payload["route"] = "addons"
        } else {
            payload["route"] = "home"
        }
        return payload
    }

    func openHiveTarget(_ target: String) {
        let trimmed = target.trimmingCharacters(in: .whitespacesAndNewlines)
        if let parsed = Self.parseHiveTaskTarget(trimmed) {
            notificationNavTaskId = parsed.taskId
            notificationNavSubagentId = ""
            notificationNavSeq += 1
            var payload: [String: Any] = ["taskId": parsed.taskId, "url": trimmed]
            if parsed.logId > 0 { payload["logId"] = parsed.logId }
            HiveWebBridge.shared.pushEvent("nav:open", payload: payload)
            return
        }
        if let payload = Self.parseHiveDeepLinkPayload(trimmed) {
            HiveWebBridge.shared.pushEvent("nav:open", payload: payload)
            return
        }
        if let url = URL(string: trimmed), ["http", "https", "mailto"].contains(url.scheme?.lowercased() ?? "") {
            NSWorkspace.shared.open(url); return
        }
        if let n = node, let srvURL = Self.serverFileURL(for: trimmed, base: n.base, token: n.token) {
            NSWorkspace.shared.open(srvURL)
        }
    }

    nonisolated static func serverFileURL(for target: String, base: String, token: String) -> URL? {
        let t = target.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (t.hasPrefix("/api/") || t.hasPrefix("/app/")), !base.isEmpty else { return nil }
        let cleanBase = base.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let fragParts = t.split(separator: "#", maxSplits: 1)
        let noFrag = String(fragParts[0]), frag = fragParts.count > 1 ? "#\(fragParts[1])" : ""
        let parts = noFrag.split(separator: "?", maxSplits: 1)
        let encPath = String(parts[0]).contains("%") ? String(parts[0]) : (String(parts[0]).addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? String(parts[0]))
        let full = parts.count > 1 ? "\(encPath)?\(parts[1])" : encPath, sep = parts.count > 1 ? "&" : "?"
        let keyAllowed = CharacterSet.urlQueryAllowed.subtracting(CharacterSet(charactersIn: "&=+"))
        let encKey = token.addingPercentEncoding(withAllowedCharacters: keyAllowed) ?? token
        return URL(string: "\(cleanBase)\(full)\(token.isEmpty ? "" : "\(sep)key=\(encKey)")\(frag)")
    }

    enum AttachmentSendResolution: Equatable, Sendable { case resolved(parts: [String]), failed(fileName: String, message: String) }
    nonisolated static func resolveAttachmentsForSend(
        draft: String, files: [URL], maxUploadBytes: Int64 = PendingAttachment.defaultMaxUploadBytes,
        upload: (PendingAttachment, Data) async -> String?
    ) async -> AttachmentSendResolution {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        var parts = trimmed.isEmpty ? [] : [trimmed]
        for url in files {
            guard let att = PendingAttachment.from(url: url, maxUploadBytes: maxUploadBytes) else {
                return .failed(fileName: url.lastPathComponent, message: "Couldn't attach \(url.lastPathComponent). File must exist and be readable.")
            }
            if att.isLocalPathRef { if !trimmed.contains(att.localPath) { parts.append(att.inlineReferenceText) }; continue }
            let data: Data? = await Task.detached(priority: .userInitiated) {
                let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                return try? Data(contentsOf: url)
            }.value
            guard let data, let path = await upload(att, data), !path.isEmpty else {
                return .failed(fileName: att.name, message: "Couldn't attach \(att.name). File couldn't be read or uploaded.")
            }
            parts.append("Attachment: \(path)")
        }
        return .resolved(parts: parts)
    }

    func decide(_ a: ApprovalItem, action: String, comment: String, alwaysAllow: Bool = false) async -> Bool {
        var body: [String: Any] = ["action": action, "decision": action, "approved": action == "approve", "comment": comment]
        if alwaysAllow && action == "approve" { body["always_allow"] = true }
        stateMutationGen &+= 1; let gen = stateMutationGen; stateEtag = ""
        optimisticDecidedApprovals[a.id] = (at: Int64(Date().timeIntervalSince1970 * 1000), gen: gen)
        approvals.removeAll { $0.id == a.id }
        guard let result = await api("POST", "/api/approvals/\(a.id)/decide", body: body) as? [String: Any] else {
            optimisticDecidedApprovals.removeValue(forKey: a.id); refreshState(); return false
        }
        if result["status"] as? String == "pending" { optimisticDecidedApprovals.removeValue(forKey: a.id) }
        refreshState()
        return true
    }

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

    nonisolated static func isRemoteServer(_ s: String) -> Bool {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return !t.isEmpty && !t.hasPrefix("http://127.0.0.1:8790") && !t.hasPrefix("http://localhost:8790")
    }
    nonisolated static func shouldOfferRunLocally(nodeServer: String) -> Bool { !isRemoteServer(nodeServer) }
    nonisolated static func savedVmBackupServer(nodeServer: String, backupServer: String) -> String? {
        !isRemoteServer(nodeServer) && isRemoteServer(backupServer) ? backupServer.trimmingCharacters(in: .whitespacesAndNewlines) : nil
    }
    var configuredNodeServer: String { Self.config("node")["server"] as? String ?? "" }
    var isRemoteNode: Bool { Self.isRemoteServer(configuredNodeServer) }
    var savedVmBackup: String? { Self.savedVmBackupServer(nodeServer: configuredNodeServer, backupServer: Self.config("node-vm-backup")["server"] as? String ?? "") }

    nonisolated static func kickstartDaemonSync() {
        _ = runSync("/bin/launchctl", ["kickstart", "-k", "gui/\(getuid())/app.hive.daemon"], cwd: NSHomeDirectory(), pathEnv: "")
    }

    func dismissTcc() { tccDismissed = true; if appBuild != 0 { defaults.set(appBuild, forKey: "tcc.dismissed") } }
    func openPrivacySettings() { if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(privacyPane)") { NSWorkspace.shared.open(url) } }

    func runLocally() {
        guard !startingLocal else { return }
        startingLocal = true; statusNote = "Starting Hive on this Mac…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["local-start"], cwd: NSHomeDirectory(), pathEnv: "")
            Self.invalidateConfig("node"); Self.invalidateConfig("node-vm-backup"); Self.invalidateConfig("status")
            await MainActor.run {
                me.startingLocal = false; me.statusNote = ""
                if !ok { me.flash(String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110))) }
                me.refreshAll()
            }
        }
    }

    func retryConnection() {
        guard !reconnecting else { return }
        reconnecting = true; statusNote = "Reconnecting to Hive Server…"
        let remote = isRemoteNode, me = self
        Task.detached {
            if remote { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1200)) }
            Self.invalidateConfig("node"); Self.invalidateConfig("status")
            await MainActor.run { me.reconnecting = false; me.statusNote = ""; me.refreshAll() }
        }
    }

    func reconnectToCloudVM() {
        guard !reconnecting else { return }
        reconnecting = true; statusNote = "Reconnecting to Cloud VM…"
        let me = self
        Task.detached {
            let (ok, out) = Self.runSync(Self.hiveBin, ["reconnect-vm"], cwd: NSHomeDirectory(), pathEnv: "")
            if ok { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1200)) }
            Self.invalidateConfig("node"); Self.invalidateConfig("node-vm-backup"); Self.invalidateConfig("status")
            await MainActor.run {
                me.reconnecting = false; me.statusNote = ""
                me.flash(ok ? "Reconnected to Cloud VM." : String(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(110)))
                me.refreshAll()
            }
        }
    }

    func downloadAutopilotProfile(_ kind: String, filename: String, openAfter: Bool = false) {
        Task {
            guard let req = request("GET", "/api/autopilot/profile/\(kind)", timeout: 20),
                  let (data, resp) = try? await URLSession.shared.data(for: req),
                  (resp as? HTTPURLResponse)?.statusCode == 200 else {
                flash("Couldn’t download \(filename)."); return
            }
            let dir = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first ?? URL(fileURLWithPath: NSTemporaryDirectory())
            let dst = dir.appendingPathComponent(filename)
            do {
                try data.write(to: dst, options: .atomic)
                if openAfter { NSWorkspace.shared.open(dst) } else { NSWorkspace.shared.activateFileViewerSelecting([dst]) }
                flash("Saved \(filename) to Downloads.")
            } catch { flash("Couldn’t save \(filename).") }
        }
    }
}
