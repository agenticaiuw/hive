import AppKit
import Foundation
import UniformTypeIdentifiers

// MARK: - Local-First Path Mapping, Power Observers, Node Handoff & Setup Export/Import

extension IdeStore {
    /// Map VM-internal `/opt/<name>` paths cleanly to the owner's local Mac checkout (`~/<name>`) when present,
    /// so Mac sessions, `Open Folder`, and composer pills never show `/opt/hive` when `~/hive` is the real checkout.
    nonisolated static func resolveLocalPath(_ rawPath: String, slug: String = "", home: String = NSHomeDirectory(), exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> String {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines), cleanSlug = slug.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("/opt/") {
            let tail = String(trimmed.dropFirst("/opt/".count)).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if !tail.isEmpty { let macCand = (home as NSString).appendingPathComponent(tail); if exists(macCand) { return macCand } }
        }
        if !trimmed.isEmpty { return trimmed }
        if !cleanSlug.isEmpty { let macCand = (home as NSString).appendingPathComponent(cleanSlug); if exists(macCand) { return macCand } }
        return ""
    }

    nonisolated static func displayFolderPath(_ rawPath: String, slug: String = "", home: String = NSHomeDirectory(), exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }) -> String {
        let resolved = resolveLocalPath(rawPath, slug: slug, home: home, exists: exists)
        guard !resolved.isEmpty else { return "" }
        return resolved == home ? "~" : (resolved.hasPrefix(home + "/") ? "~/" + String(resolved.dropFirst(home.count + 1)) : resolved)
    }

    func flushAllDraftsSynchronously() {
        HiveWebBridge.shared.pushEvent("app:flushDrafts", payload: ["reason": "quit"])
        DurableOutboxStore.shared.persist()
        defaults.synchronize()
    }

    private static var powerReportEpoch: Int = 0
    private static var safariWatchdogTimer: Timer?

    private func reportMacAwakeWithRetry() {
        Self.powerReportEpoch &+= 1
        let epoch = Self.powerReportEpoch
        Task { @MainActor [weak self] in
            for delayNs: UInt64 in [0, 3_000_000_000, 8_000_000_000, 15_000_000_000] {
                if delayNs > 0 { try? await Task.sleep(nanoseconds: delayNs) }
                guard let self, Self.powerReportEpoch == epoch else { return }
                if let res = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "awake"], timeout: 8) as? [String: Any],
                   res["ok"] as? Bool == true { return }
            }
        }
    }

    func installPowerObservers() {
        guard !powerObserversInstalled else { return }; powerObserversInstalled = true
        let nc = NSWorkspace.shared.notificationCenter
        nc.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; Self.powerReportEpoch &+= 1; self.flushAllDraftsSynchronously(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "sleeping"], timeout: 5) }
        }
        nc.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; HiveInstance.registerSafariExtension(); await self.ensureDaemonOnWake(); self.refreshMacUpdateAvailability(); self.reportMacAwakeWithRetry(); self.refreshState(); await self.drainDurableOutbox() }
        }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.flushAllDraftsSynchronously() }
        }
        Self.safariWatchdogTimer?.invalidate()
        Self.safariWatchdogTimer = Timer.scheduledTimer(withTimeInterval: 60.0, repeats: true) { _ in
            HiveInstance.ensureSafariExtensionRegisteredIfNeeded()
        }
        reportMacAwakeWithRetry()
        if DurableOutboxStore.shared.hasPending {
            Task { @MainActor [weak self] in try? await Task.sleep(for: .milliseconds(900)); await self?.drainDurableOutbox() }
        }
    }

    func handoffSession(taskId: Int, target: String) {
        guard taskId > 0 else { return }
        if target == "vm" { statusNote = "Syncing workspace & moving to Cloud VM…" }
        Task {
            let r = await api("POST", "/api/tasks/\(taskId)/handoff-node", body: ["target": target], timeout: 90) as? [String: Any]
            statusNote = ""
            if let r, r["ok"] as? Bool == true {
                let note = (r["note"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                flash(note.isEmpty ? (target == "vm" ? "Handed off to 24/7 Cloud VM" : "Switched to Local-First on Mac") : note)
                refreshState()
            } else {
                flash("Couldn’t switch execution node")
            }
        }
    }

    func exportHiveSetup() {
        Task { [weak self] in
            guard let self, let data = await self.apiData("GET", "/api/setup/export", timeout: 20), !data.isEmpty else {
                self?.flash("Couldn’t export Hive setup"); return
            }
            let panel = NSSavePanel()
            panel.allowedContentTypes = [.json]; panel.nameFieldStringValue = "my-hive.hive-setup.json"; panel.title = "Export Shareable Hive Setup (PII Scrubbed)"
            panel.begin { [weak self] resp in
                guard resp == .OK, let url = panel.url else { return }
                do { try data.write(to: url, options: .atomic); Task { @MainActor in self?.flash("Saved PII-scrubbed setup to \(url.lastPathComponent)") } }
                catch { Task { @MainActor in self?.flash("Save failed: \(error.localizedDescription)") } }
            }
        }
    }

    func importHiveSetup() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]; panel.allowsMultipleSelection = false; panel.title = "Import & Migrate Hive Setup (.hive-setup.json)"
        panel.begin { [weak self] resp in
            guard resp == .OK, let url = panel.url, let raw = try? Data(contentsOf: url), let obj = try? JSONSerialization.jsonObject(with: raw) as? [String: Any] else { return }
            Task { @MainActor [weak self] in
                guard let self else { return }
                if let res = await self.api("POST", "/api/setup/import", body: obj, timeout: 30) as? [String: Any], res["ok"] as? Bool == true {
                    let apps = (res["apps_installed"] as? NSNumber)?.intValue ?? 0, rules = (res["rules_imported"] as? NSNumber)?.intValue ?? 0, steps = (res["steps_applied"] as? [String])?.count ?? 0
                    self.flash("Imported \(apps) apps, \(rules) rules" + (steps > 0 ? " (\(steps) migrations applied)" : "")); self.refreshState()
                } else { self.flash("Couldn’t import Hive setup") }
            }
        }
    }

    func ensureDaemonOnWake() async {
        await Task.detached {
            let req = URLRequest(url: URL(string: "http://127.0.0.1:8793/health")!, timeoutInterval: 2.5)
            if (try? await URLSession.shared.data(for: req)) == nil { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1000)) }
        }.value
    }
}
