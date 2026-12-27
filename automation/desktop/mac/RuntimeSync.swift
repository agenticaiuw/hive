import AppKit
import AVFoundation
import Foundation
import SwiftUI
import UniformTypeIdentifiers

@MainActor
final class MacTtsPlaybackDelegate: NSObject, AVSpeechSynthesizerDelegate, NSSoundDelegate {
    static let shared = MacTtsPlaybackDelegate()
    var activeSession: Int = 0
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
    }
    nonisolated func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
    }
    nonisolated func sound(_ sound: NSSound, didFinishPlaying flag: Bool) {
        Task { @MainActor in IdeStore.shared.finishTtsPlayback(session: Self.shared.activeSession) }
    }
}

// MARK: - Updates, Local-First Path Mapping, Sleep Failover & Full Hive Setup Export/Import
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

    enum MacUpdatePhase: Equatable { case upToDate, available, readyToRestart }
    nonisolated static var pendingUpdateBundlePath: String { NSHomeDirectory() + "/.config/hive/pending-update/Hive.app" }
    nonisolated static let latestReleaseVersionURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/version")!
    nonisolated static let latestReleaseZipURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.zip")!
    nonisolated static let remoteCheckInterval: TimeInterval = 120, localCheckoutCheckInterval: TimeInterval = 30
    static var remoteReleaseSha: String? = nil, localCheckoutSha: String? = nil, localCheckoutDirtyMacSwift = false, localCheckoutDirtyMacSwiftDate: Date? = nil, localCheckoutIsAncestor = false
    private static var remoteReleaseIsAncestor = false, lastRemoteReleaseCheck: Date = .distantPast, remoteCheckInFlight = false, lastLocalCheckoutCheck: Date = .distantPast, localCheckoutCheckInFlight = false

    nonisolated static func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool) -> MacUpdatePhase {
        staleOnDisk ? .readyToRestart : (newerSourceAvailable ? .available : (stagedPending ? .readyToRestart : .upToDate))
    }

    nonisolated static func validGitSha(_ raw: String?) -> String? {
        guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), (7...12).contains(s.count),
              s.unicodeScalars.allSatisfy({ ($0 >= "0" && $0 <= "9") || ($0 >= "a" && $0 <= "f") }) else { return nil }
        return s
    }

    nonisolated static func sameGitSha(_ a: String?, _ b: String?) -> Bool {
        guard let x = validGitSha(a), let y = validGitSha(b) else { return false }
        let n = min(x.count, y.count); return x.prefix(n) == y.prefix(n)
    }

    nonisolated static func bundleGitSha(at bundlePath: String) -> String? {
        validGitSha(NSDictionary(contentsOfFile: (bundlePath as NSString).appendingPathComponent("Contents/Info.plist"))?["HiveGitSha"] as? String)
    }

    nonisolated static func isAllowedLocalFastPath(_ path: String, home: String = NSHomeDirectory()) -> Bool {
        let std = URL(fileURLWithPath: path).standardized.path
        return [home + "/hive/target/Hive.app", home + "/.config/hive/pending-update/Hive.app"].map { URL(fileURLWithPath: $0).standardized.path }.contains(std)
    }

    nonisolated private static func teamIdentifier(at bundlePath: String) -> String? {
        let val = runSync("/usr/bin/codesign", ["-dv", bundlePath], cwd: NSHomeDirectory(), pathEnv: "").1
            .split(whereSeparator: \.isNewline).first { $0.hasPrefix("TeamIdentifier=") }
            .map { $0.dropFirst("TeamIdentifier=".count).trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        return (!val.isEmpty && val != "not set") ? val : nil
    }

    nonisolated private static func ensureMinExeDate(at bundlePath: String, minDate: Date) {
        let exe = bundlePath + "/Contents/MacOS/HiveIDE"
        if (((try? FileManager.default.attributesOfItem(atPath: exe)[.modificationDate]) as? Date) ?? .distantPast) < minDate { try? FileManager.default.setAttributes([.modificationDate: minDate], ofItemAtPath: exe) }
    }

    nonisolated static func isTrustedLocalFastBundle(at path: String) -> Bool {
        guard let info = NSDictionary(contentsOfFile: (path as NSString).appendingPathComponent("Contents/Info.plist")),
              let raw = info["HiveLocalFast"], CFGetTypeID(raw as CFTypeRef) == CFBooleanGetTypeID(), (raw as? Bool) == true,
              (info["CFBundleIdentifier"] as? String) == "app.hive.mac",
              ((try? spawnTool("/usr/bin/codesign", ["--verify", "--deep", "--strict", path], wait: true)) == 0) else { return false }
        return teamIdentifier(at: Bundle.main.bundlePath).map { teamIdentifier(at: path) == $0 } ?? true
    }

    nonisolated static func isLocalCheckoutNewer(runningSha: String?, checkoutSha: String?, pendingSha: String?, stagedPending: Bool, dirtyMacSwift: Bool, dirtyDate: Date?, baselineDate: Date, hasBuildScript: Bool, checkoutIsAncestor: Bool = false) -> Bool {
        guard hasBuildScript else { return false }
        if dirtyMacSwift, let d = dirtyDate, d.timeIntervalSince(baselineDate) > 5 { return true }
        guard let run = validGitSha(runningSha), let head = validGitSha(checkoutSha), !sameGitSha(run, head), !checkoutIsAncestor else { return false }
        return !(stagedPending && (validGitSha(pendingSha).map { sameGitSha($0, head) } ?? false))
    }

    nonisolated static func isRemoteReleaseNewer(runningSha: String?, remoteSha: String?, pendingSha: String?, stagedPending: Bool, staleOnDisk: Bool, newerLocalSource: Bool, remoteAlreadyAncestor: Bool = false) -> Bool {
        guard !staleOnDisk, !stagedPending, !newerLocalSource, let run = validGitSha(runningSha), let rem = validGitSha(remoteSha),
              !sameGitSha(run, rem), !remoteAlreadyAncestor else { return false }
        return !(validGitSha(pendingSha).map { sameGitSha($0, rem) } ?? false)
    }

    private func evaluateLocalAndCachedUpdate() -> (runDate: Date, runSha: String?, stale: Bool, stagedPending: Bool, newerLocalSource: Bool, localCheckoutNewer: Bool, remoteAvailable: Bool) {
        let fm = FileManager.default, exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let runDate = exeDate(Bundle.main.executableURL?.path ?? "/Applications/Hive.app/Contents/MacOS/HiveIDE") ?? .distantPast
        let pendingDate = exeDate(Self.pendingUpdateBundlePath + "/Contents/MacOS/HiveIDE"), sourceDate = exeDate(NSHomeDirectory() + "/hive/target/Hive.app/Contents/MacOS/HiveIDE")
        let runSha = Self.validGitSha(Bundle.main.object(forInfoDictionaryKey: "HiveGitSha") as? String), pendingSha = Self.bundleGitSha(at: Self.pendingUpdateBundlePath)
        let stale = VoiceEngine.isExecutableStaleOnDisk(), stagedPending = pendingDate.map { $0.timeIntervalSince(runDate) > 5 } ?? false
        let baselineDate = stagedPending ? max(runDate, pendingDate ?? runDate) : runDate
        let newerLocalSource = sourceDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false
        let hasPkg = fm.fileExists(atPath: NSHomeDirectory() + "/hive/automation/desktop/package.sh"), checkoutSha = Self.localCheckoutSha
        let dirtySinceBaseline = Self.localCheckoutDirtyMacSwift && (Self.localCheckoutDirtyMacSwiftDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false)
        let localCheckoutNewer = !stale && !newerLocalSource && Self.isLocalCheckoutNewer(runningSha: runSha, checkoutSha: checkoutSha, pendingSha: pendingSha, stagedPending: stagedPending, dirtyMacSwift: Self.localCheckoutDirtyMacSwift, dirtyDate: Self.localCheckoutDirtyMacSwiftDate, baselineDate: baselineDate, hasBuildScript: hasPkg, checkoutIsAncestor: Self.localCheckoutIsAncestor)
        let remoteSha = Self.remoteReleaseSha
        let remoteAvailable = !localCheckoutNewer && Self.isRemoteReleaseNewer(runningSha: runSha, remoteSha: remoteSha, pendingSha: pendingSha, stagedPending: stagedPending, staleOnDisk: stale, newerLocalSource: newerLocalSource, remoteAlreadyAncestor: Self.remoteReleaseIsAncestor)
        let phase = Self.macUpdatePhase(staleOnDisk: stale, stagedPending: stagedPending, newerSourceAvailable: newerLocalSource || localCheckoutNewer || remoteAvailable)
        macUpdateAvailable = phase == .available; macUpdateStaged = stagedPending && phase == .readyToRestart; macUpdateNeedsRestart = phase == .readyToRestart
        if phase == .readyToRestart { macUpdateDetail = stale ? "Update installed on disk — restart Hive when ready" : "Installed — restart Hive when ready (or applies on next quit)" }
        else if newerLocalSource { let fmt = DateFormatter(); fmt.dateFormat = "h:mm a"; macUpdateDetail = "New build ready (\(fmt.string(from: sourceDate ?? Date()))) — installs without restarting" }
        else if localCheckoutNewer { macUpdateDetail = dirtySinceBaseline ? "Local Mac Swift changes ready — builds and stages locally" : (checkoutSha.map { "Local checkout (\($0.prefix(7))) is newer — builds and stages locally" } ?? "Local checkout has updates — builds and stages locally") }
        else if remoteAvailable, let sha = remoteSha { macUpdateDetail = "New GitHub release (\(sha.prefix(7))) — installs without restarting" }
        else { macUpdateDetail = "Up to date" }
        return (runDate, runSha, stale, stagedPending, newerLocalSource, localCheckoutNewer, remoteAvailable)
    }

    private func refreshLocalCheckoutStatusIfDue(runningSha: String?, force: Bool = false) {
        let repoDir = NSHomeDirectory() + "/hive", now = Date()
        guard FileManager.default.fileExists(atPath: repoDir + "/.git"), !Self.localCheckoutCheckInFlight,
              force || now.timeIntervalSince(Self.lastLocalCheckoutCheck) >= Self.localCheckoutCheckInterval else { return }
        Self.lastLocalCheckoutCheck = now; Self.localCheckoutCheckInFlight = true
        Task.detached(priority: .utility) {
            let headRes = Self.runSync("/usr/bin/git", ["-C", repoDir, "rev-parse", "--short=12", "HEAD"], cwd: repoDir, pathEnv: "")
            let headSha = headRes.0 ? Self.validGitSha(headRes.1) : nil
            let isAncestor = headSha != nil && runningSha != nil && !Self.sameGitSha(headSha, runningSha)
                && Self.runSync("/usr/bin/git", ["-C", repoDir, "merge-base", "--is-ancestor", headSha!, runningSha!], cwd: repoDir, pathEnv: "").0
            let dirtyRes = Self.runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--", "automation/desktop/mac/*.swift"], cwd: repoDir, pathEnv: "")
            let dirtyDates = dirtyRes.0 ? dirtyRes.1.split(whereSeparator: \.isNewline).compactMap { line -> Date? in
                guard line.count > 3 else { return nil }
                let rel = String(line.dropFirst(3)).trimmingCharacters(in: .whitespaces).components(separatedBy: " -> ").last ?? ""
                return (try? FileManager.default.attributesOfItem(atPath: (repoDir as NSString).appendingPathComponent(rel))[.modificationDate]) as? Date
            } : []
            await MainActor.run { [weak self] in
                Self.localCheckoutCheckInFlight = false; Self.lastLocalCheckoutCheck = Date()
                Self.localCheckoutSha = headSha; Self.localCheckoutIsAncestor = isAncestor
                Self.localCheckoutDirtyMacSwift = !dirtyDates.isEmpty; Self.localCheckoutDirtyMacSwiftDate = dirtyDates.max()
                _ = self?.evaluateLocalAndCachedUpdate()
            }
        }
    }

    func refreshMacUpdateAvailability(announce: Bool = false) {
        let local = evaluateLocalAndCachedUpdate()
        refreshLocalCheckoutStatusIfDue(runningSha: local.runSha, force: announce)
        if local.stale || local.stagedPending || local.newerLocalSource || local.localCheckoutNewer { if announce { flash(macUpdateDetail) }; return }
        let now = Date(), due = local.runSha != nil && !Self.remoteCheckInFlight && now.timeIntervalSince(Self.lastRemoteReleaseCheck) >= Self.remoteCheckInterval
        guard announce || due else { return }
        if announce { flash("Checking GitHub Releases…") }
        Self.lastRemoteReleaseCheck = now; Self.remoteCheckInFlight = true
        let runSha = local.runSha
        Task.detached(priority: .utility) {
            let req = URLRequest(url: Self.latestReleaseVersionURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 8)
            let fetchedSha: String?
            if let (data, resp) = try? await URLSession.shared.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 { fetchedSha = Self.validGitSha(String(data: data, encoding: .utf8)) } else { fetchedSha = nil }
            let repoDir = NSHomeDirectory() + "/hive"
            let isAncestor = (fetchedSha != nil && runSha != nil && FileManager.default.fileExists(atPath: repoDir + "/.git"))
                && ((try? Self.spawnTool("/usr/bin/git", ["-C", repoDir, "merge-base", "--is-ancestor", fetchedSha!, runSha!], wait: true)) == 0)
            await MainActor.run { [weak self] in
                Self.remoteCheckInFlight = false; Self.lastRemoteReleaseCheck = Date()
                if let rem = fetchedSha { Self.remoteReleaseSha = rem; Self.remoteReleaseIsAncestor = isAncestor }
                guard let self else { return }
                _ = self.evaluateLocalAndCachedUpdate()
                if announce { self.flash(fetchedSha == nil && !self.macUpdateAvailable && !self.macUpdateNeedsRestart ? "Couldn’t reach GitHub Releases" : self.macUpdateDetail) }
            }
        }
    }

    func flushAllDraftsSynchronously() {
        let k = sessionDraftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if !k.isEmpty, !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { uiDrafts[k] = input; uiDraftTimestamps[k] = Int64(Date().timeIntervalSince1970 * 1000) }
        defaults.set(uiDrafts, forKey: "hive.ui_drafts"); defaults.set(uiDraftTimestamps, forKey: "hive.ui_drafts_ts"); defaults.set(Array(dirtyDraftKeys), forKey: "hive.dirty_draft_keys"); defaults.synchronize()
    }

    nonisolated private static func spawnTool(_ path: String, _ args: [String], extraEnv: [String: String] = [:], wait: Bool = false) throws -> Int32 {
        let p = Process(); p.executableURL = URL(fileURLWithPath: path); p.arguments = args
        if !extraEnv.isEmpty { p.environment = ProcessInfo.processInfo.environment.merging(extraEnv) { _, n in n } }
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run()
        if wait { p.waitUntilExit(); return p.terminationStatus }; return 0
    }

    nonisolated private static func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String, allowLocalFast: Bool = false) -> String? {
        let fm = FileManager.default, pendingDir = (pending as NSString).deletingLastPathComponent
        do {
            let spctlOk = (try? spawnTool("/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", source], wait: true)) == 0
            if !spctlOk && !(allowLocalFast && isTrustedLocalFastBundle(at: source)) { return unnotarizedError }
            let tmp = pendingDir + "/.Hive.app.tmp.\(ProcessInfo.processInfo.processIdentifier)"
            try? fm.createDirectory(atPath: pendingDir, withIntermediateDirectories: true); try? fm.removeItem(atPath: tmp)
            if try spawnTool("/usr/bin/ditto", ["--noqtn", source, tmp], wait: true) != 0 { try? fm.removeItem(atPath: tmp); return "Couldn’t stage Hive.app update" }
            ensureMinExeDate(at: tmp, minDate: minExeDate)
            try? fm.removeItem(atPath: pending); try fm.moveItem(atPath: tmp, toPath: pending)
            return nil
        } catch { return "Install failed: \(error.localizedDescription)" }
    }

    nonisolated private static func standaloneInstallScript(reopen: Bool, allowLocalFast: Bool = false) -> String {
        let reopenCmd = reopen ? "open /Applications/Hive.app; " : ""
        // Keep zero single quotes inside this string because callers embed it inside `/bin/sh -c '...'`.
        let trustCheck = allowLocalFast
            ? "trust_ok=0; if /usr/sbin/spctl -a -t exec -vv \"$1\" >/dev/null 2>&1; then trust_ok=1; elif { [ \"$1\" = \"$HOME/hive/target/Hive.app\" ] || [ \"$1\" = \"$HOME/.config/hive/pending-update/Hive.app\" ]; } && [ \"$(/usr/libexec/PlistBuddy -c \"Print :HiveLocalFast\" \"$1/Contents/Info.plist\" 2>/dev/null)\" = \"true\" ] && [ \"$(/usr/libexec/PlistBuddy -c \"Print :CFBundleIdentifier\" \"$1/Contents/Info.plist\" 2>/dev/null)\" = \"app.hive.mac\" ] && /usr/bin/codesign --verify --deep --strict \"$1\" >/dev/null 2>&1; then it=$(/usr/bin/codesign -dv /Applications/Hive.app 2>&1 | sed -n s/^TeamIdentifier=//p | head -n 1); st=$(/usr/bin/codesign -dv \"$1\" 2>&1 | sed -n s/^TeamIdentifier=//p | head -n 1); if [ -z \"$it\" ] || [ \"$it\" = \"not set\" ] || [ \"$st\" = \"$it\" ]; then trust_ok=1; fi; fi; [ \"$trust_ok\" = \"1\" ] || exit 1"
            : "/usr/sbin/spctl -a -t exec -vv \"$1\" >/dev/null 2>&1 || exit 1"
        return "sleep 0.6; for _ in $(seq 1 60); do pgrep -x HiveIDE >/dev/null || break; sleep 0.1; done; pgrep -x HiveIDE >/dev/null && exit 3; \(trustCheck); staged=\"/Applications/.Hive.app.staging.$$\"; old=\"/Applications/.Hive.app.old.$$\"; rm -rf \"$staged\" \"$old\"; /usr/bin/ditto --noqtn \"$1\" \"$staged\" || exit 1; ([ ! -d /Applications/Hive.app ] || mv /Applications/Hive.app \"$old\") && mv \"$staged\" /Applications/Hive.app || { [ -d \"$old\" ] && [ ! -d /Applications/Hive.app ] && mv \"$old\" /Applications/Hive.app; rm -rf \"$staged\"; exit 1; }; rm -rf \"$old\" \"$HOME/.config/hive/pending-update\"; \(reopenCmd)launchctl kickstart -k \"gui/$(id -u)/app.hive.daemon\" >/dev/null 2>&1 || true"
    }

    /// Runs `automation/desktop/package.sh mac-fast` in background to build & stage a local update quickly.
    func buildLocalFastMacUpdate() {
        let home = NSHomeDirectory(), pkg = home + "/hive/automation/desktop/package.sh", pending = Self.pendingUpdateBundlePath
        guard !macUpdateInstalling else { return }
        guard FileManager.default.fileExists(atPath: pkg) else { flash("Missing local build script at ~/hive/automation/desktop/package.sh"); return }
        flushAllDraftsSynchronously(); macUpdateInstalling = true
        flash("Building local Hive update in background (Hive will stay open)…")
        let runDate = (try? FileManager.default.attributesOfItem(atPath: Bundle.main.executableURL?.path ?? "/Applications/Hive.app/Contents/MacOS/HiveIDE")[.modificationDate]) as? Date
        let minDate = max(Date(), (runDate ?? .distantPast).addingTimeInterval(10))
        Task.detached(priority: .userInitiated) {
            let buildPath = "\(home)/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:\(ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin")"
            let res = Self.runSync("/bin/sh", [pkg, "mac-fast"], cwd: home, pathEnv: buildPath)
            let errMsg: String? = !res.0 ? "Local build failed: \((res.1.split(whereSeparator: \.isNewline).last.map(String.init) ?? "failed").prefix(120))" : (FileManager.default.fileExists(atPath: pending) ? { Self.ensureMinExeDate(at: pending, minDate: minDate); return nil }() : "Local build finished but no staged bundle was found")
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.macUpdateInstalling = false
                if let errMsg { self.flash(errMsg); return }
                self.refreshMacUpdateAvailability(); self.flash("Update ready — click Restart to Update whenever you’re ready")
            }
        }
    }

    /// Install-only: verifies notarization (or trusted local-fast bundle) and stages the update without quitting or restarting Hive.
    func installMacApp() {
        guard !macUpdateInstalling else { return }
        flushAllDraftsSynchronously()
        let state = evaluateLocalAndCachedUpdate()
        let source = NSHomeDirectory() + "/hive/target/Hive.app", pending = Self.pendingUpdateBundlePath, minDate = max(Date(), state.runDate.addingTimeInterval(10))
        let useLocal = FileManager.default.fileExists(atPath: source) && state.newerLocalSource
        if !useLocal && state.localCheckoutNewer {
            buildLocalFastMacUpdate()
            return
        }
        guard useLocal || (state.remoteAvailable && Self.remoteReleaseSha != nil) else {
            if let u = URL(string: "https://github.com/agenticaiuw/hive/releases/latest") { NSWorkspace.shared.open(u); flash("Opened latest Hive release") }
            return
        }
        macUpdateInstalling = true
        flash(useLocal ? "Installing update in background (Hive will stay open)…" : "Downloading Hive \(Self.remoteReleaseSha!.prefix(7)) in background (Hive will stay open)…")
        Task.detached(priority: .userInitiated) {
            let errMsg: String?
            if useLocal {
                errMsg = Self.stageNotarizedApp(from: source, to: pending, minExeDate: minDate, unnotarizedError: "Can’t install unnotarized build — run package.sh mac-fast or mac first", allowLocalFast: Self.isAllowedLocalFastPath(source))
            } else {
                let fm = FileManager.default, dlDir = NSTemporaryDirectory() + "hive-release-\(UUID().uuidString)"
                let zipPath = dlDir + "/Hive-Mac.zip", unpackDir = dlDir + "/unpacked"
                defer { try? fm.removeItem(atPath: dlDir) }
                do {
                    try fm.createDirectory(atPath: unpackDir, withIntermediateDirectories: true)
                    let (tempURL, resp) = try await URLSession.shared.download(for: URLRequest(url: Self.latestReleaseZipURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 180))
                    guard (resp as? HTTPURLResponse)?.statusCode == 200 else { throw NSError(domain: "HiveUpdate", code: 1, userInfo: [NSLocalizedDescriptionKey: "Couldn’t download Hive release from GitHub"]) }
                    try fm.moveItem(at: tempURL, to: URL(fileURLWithPath: zipPath))
                    guard try Self.spawnTool("/usr/bin/ditto", ["-x", "-k", zipPath, unpackDir], wait: true) == 0 else { throw NSError(domain: "HiveUpdate", code: 2, userInfo: [NSLocalizedDescriptionKey: "Couldn’t unpack downloaded Hive update"]) }
                    let unpackedApp = unpackDir + "/Hive.app"
                    guard fm.fileExists(atPath: unpackedApp) else { throw NSError(domain: "HiveUpdate", code: 3, userInfo: [NSLocalizedDescriptionKey: "Downloaded archive missing Hive.app"]) }
                    errMsg = Self.stageNotarizedApp(from: unpackedApp, to: pending, minExeDate: minDate, unnotarizedError: "Downloaded build failed notarization check")
                } catch { errMsg = error.localizedDescription }
            }
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.macUpdateInstalling = false
                if let errMsg { self.flash(errMsg); return }
                self.refreshMacUpdateAvailability(); self.flash("Update installed — click Restart Hive whenever you’re ready")
            }
        }
    }

    /// Explicit user-triggered restart to apply an installed/staged or on-disk update.
    func restartToApplyMacUpdate() {
        flushAllDraftsSynchronously(); applyingUpdateRestart = true
        let pending = Self.pendingUpdateBundlePath, src = FileManager.default.fileExists(atPath: pending) ? pending : (NSHomeDirectory() + "/hive/target/Hive.app")
        let pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        if FileManager.default.fileExists(atPath: src) {
            let hasPkg = FileManager.default.fileExists(atPath: pkg)
            let allowLocal = Self.isAllowedLocalFastPath(src)
            flash("Restarting Hive to apply update…")
            Task { [weak self] in
                _ = await self?.api("POST", "/api/approvals/resolve-event", body: ["event": "restart_hive", "detail": "Owner clicked Restart Hive to apply installed update"], timeout: 3)
                do {
                    if hasPkg { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.4; HIVE_APPROVE_RESTART=1 /bin/sh \"$1\" mac-install \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, src, logPath], extraEnv: ["HIVE_APPROVE_RESTART": "1"]) }
                    else { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: true, allowLocalFast: allowLocal))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", src, logPath]) }
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
                } catch { self?.applyingUpdateRestart = false; self?.flash("Restart failed: \(error.localizedDescription)") }
            }
            return
        }
        if VoiceEngine.isExecutableStaleOnDisk(), FileManager.default.fileExists(atPath: "/Applications/Hive.app") {
            flash("Restarting Hive…"); _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.5; open /Applications/Hive.app' </dev/null >/dev/null 2>&1 &"])
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
        }
    }

    func applyStagedUpdateOnQuitIfPending() {
        guard !applyingUpdateRestart else { return }
        let pending = Self.pendingUpdateBundlePath, pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        guard FileManager.default.fileExists(atPath: pending) else { return }
        let allowLocal = Self.isAllowedLocalFastPath(pending)
        if FileManager.default.fileExists(atPath: pkg) { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.8; /bin/sh \"$1\" mac-install --if-closed \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, pending, logPath]) }
        else { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: false, allowLocalFast: allowLocal))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", pending, logPath]) }
    }

    func installPowerObservers() {
        guard !powerObserversInstalled else { return }; powerObserversInstalled = true
        let nc = NSWorkspace.shared.notificationCenter
        nc.addObserver(forName: NSWorkspace.willSleepNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; self.flushAllDraftsSynchronously(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "sleeping"], timeout: 5) }
        }
        nc.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in guard let self else { return }; await self.ensureDaemonOnWake(); self.refreshMacUpdateAvailability(); _ = await self.api("POST", "/api/nodes/power", body: ["node": "mac", "state": "awake"], timeout: 8); self.refreshState() }
        }
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.flushAllDraftsSynchronously() }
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

    // MARK: - Read Aloud (Kokoro TTS + System Voice + Immediate Stop) & Message Queue
    nonisolated static var localTtsCmdPath: String { NSHomeDirectory() + "/.config/hive/tts-cmd" }
    nonisolated static var localTtsModelPath: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/kokoro-en-v0_19/model.onnx" }
    nonisolated static var localTtsLexiconPath: String { NSHomeDirectory() + "/.config/hive/addons/kokoro-tts/kokoro-en-v0_19/lexicon-en-us.txt" }
    nonisolated static func isLocalTtsLexiconReady(at path: String = localTtsLexiconPath) -> Bool {
        ((try? FileManager.default.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0) >= 100_000
    }
    nonisolated static func isLocalTtsInstalled(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default
        return fm.isExecutableFile(atPath: cmdPath) && fm.fileExists(atPath: modelPath) && isLocalTtsLexiconReady(at: lexiconPath)
    }
    nonisolated static func needsLocalTtsRepair(cmdPath: String = localTtsCmdPath, modelPath: String = localTtsModelPath, lexiconPath: String = localTtsLexiconPath) -> Bool {
        let fm = FileManager.default
        return fm.fileExists(atPath: modelPath) && (!fm.isExecutableFile(atPath: cmdPath) || !isLocalTtsLexiconReady(at: lexiconPath))
    }
    nonisolated static func summarizeTtsError(_ stderr: String, exitCode: Int32) -> String {
        let lines = stderr.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        var clean = lines.last(where: { !$0.contains("OOV word skipped:") }) ?? lines.last ?? ""
        if let r = clean.range(of: #":\d+\s+"#, options: .regularExpression), clean[..<r.lowerBound].contains(".h:") || clean[..<r.lowerBound].contains(".cc:") {
            clean = String(clean[r.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if clean.isEmpty { return exitCode != 0 ? "exit \(exitCode)" : "empty audio" }
        return clean.count > 96 ? String(clean.prefix(95)) + "…" : clean
    }

    private static let macTtsSynth: AVSpeechSynthesizer = { let s = AVSpeechSynthesizer(); s.delegate = MacTtsPlaybackDelegate.shared; return s }()
    private static var macTtsSound: NSSound? = nil

    private func playTtsAudio(_ data: Data, session: Int) -> Bool {
        guard data.count > 44, let snd = NSSound(data: data) else { return false }
        snd.delegate = MacTtsPlaybackDelegate.shared; Self.macTtsSound = snd
        if !snd.play() { finishTtsPlayback(session: session) }
        return true
    }

    func refreshTtsStatus() {
        var next = ttsStatus; next.localInstalled = Self.isLocalTtsInstalled(); ttsStatus = next
        Task { [weak self] in
            guard let self, let r = await self.api("GET", "/api/tts/status", timeout: 8, idempotent: true) as? [String: Any] else { return }
            var st = self.ttsStatus
            st.localInstalled = Self.isLocalTtsInstalled(); st.vmInstalled = r["vm_installed"] as? Bool ?? false
            st.sizeMb = (r["size_mb"] as? NSNumber)?.intValue ?? 310; st.model = r["model"] as? String ?? st.model
            if let set = r["settings"] as? [String: Any], let runOn = set["run_on"] as? String, !runOn.isEmpty { st.runOn = runOn }
            self.ttsStatus = st
        }
    }

    func setTtsRunOn(_ runOn: String) {
        var st = ttsStatus; st.runOn = runOn; ttsStatus = st
        Task { [weak self] in _ = await self?.api("POST", "/api/tts/settings", body: ["run_on": runOn], timeout: 10); self?.refreshTtsStatus() }
    }

    func installLocalTts(thenSpeak: (text: String, label: String)? = nil) {
        guard !ttsInstallingLocal else { return }
        let repairing = Self.needsLocalTtsRepair()
        ttsInstallingLocal = true
        flash(repairing ? "Updating Kokoro TTS lexicon (~6 MB)…" : "Downloading Kokoro TTS (~310 MB, one-time)…")
        let bin = Self.hiveBin
        Task.detached(priority: .userInitiated) {
            let res = Self.runSync(bin, ["addon", "install", "kokoro-tts"], cwd: NSHomeDirectory(), pathEnv: "", mergeStderr: true)
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.ttsInstallingLocal = false; self.refreshTtsStatus()
                if res.0 && Self.isLocalTtsInstalled() {
                    self.flash("Kokoro TTS voice is ready.")
                    if let pending = thenSpeak { self.playSpokenText(pending.text, label: pending.label) }
                } else if repairing, let pending = thenSpeak {
                    self.flash("Kokoro TTS failed (\(Self.summarizeTtsError(res.1, exitCode: 1))) — using system voice")
                    self.playSpokenText(pending.text, label: pending.label, forceSystemVoice: true)
                } else {
                    let msg = res.1.trimmingCharacters(in: .whitespacesAndNewlines)
                    self.flash(msg.isEmpty ? "Kokoro TTS install failed." : String(msg.prefix(160)))
                }
            }
        }
    }

    func finishTtsPlayback(session: Int) {
        guard session == ttsSessionSeq else { return }
        Self.macTtsSound = nil; ttsSpeaking = false; ttsLabel = ""
    }

    func stopReadAloud() {
        ttsSessionSeq &+= 1; ttsWorkTask?.cancel(); ttsWorkTask = nil
        if let p = ttsLocalProc, p.isRunning { p.terminate() }; ttsLocalProc = nil
        Self.macTtsSound?.delegate = nil; Self.macTtsSound?.stop(); Self.macTtsSound = nil
        if Self.macTtsSynth.isSpeaking || Self.macTtsSynth.isPaused { Self.macTtsSynth.stopSpeaking(at: .immediate) }
        ttsSpeaking = false; ttsLabel = ""
    }

    func downloadTtsAndSpeak() {
        guard let req = pendingTtsDownload else { return }
        pendingTtsDownload = nil; installLocalTts(thenSpeak: (req.text, req.label))
    }

    func useSystemVoiceAndSpeak() {
        guard let req = pendingTtsDownload else { return }
        pendingTtsDownload = nil; ttsAllowSystemVoiceSession = true
        playSpokenText(req.text, label: req.label, forceSystemVoice: true)
    }

    func playSpokenText(_ text: String, label: String = "Read Aloud", forceSystemVoice: Bool = false) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let localOk = Self.isLocalTtsInstalled()
        if ttsStatus.localInstalled != localOk { var st = ttsStatus; st.localInstalled = localOk; ttsStatus = st }
        if !forceSystemVoice && !localOk && Self.needsLocalTtsRepair() && ttsStatus.runOn != "vm" {
            if ttsInstallingLocal { flash("Updating Kokoro TTS lexicon…"); return }
            installLocalTts(thenSpeak: (clean, label)); return
        }
        if !forceSystemVoice && !localOk && !ttsStatus.vmInstalled && !ttsAllowSystemVoiceSession {
            pendingTtsDownload = PendingTtsDownload(text: clean, label: label, sizeMb: ttsStatus.sizeMb); return
        }
        stopReadAloud()
        let mySeq = ttsSessionSeq
        MacTtsPlaybackDelegate.shared.activeSession = mySeq; ttsSpeaking = true; ttsLabel = label
        let preferLocal = localOk && ttsStatus.runOn != "vm", preferVm = ttsStatus.vmInstalled
        ttsWorkTask = Task { [weak self] in
            guard let self else { return }
            var localFailureReason: String? = nil
            if !forceSystemVoice && preferLocal {
                let wavPath = NSTemporaryDirectory() + "hive-mac-tts-\(mySeq).wav", txtPath = NSTemporaryDirectory() + "hive-mac-tts-\(mySeq).txt"
                try? String(clean.prefix(3200)).write(toFile: txtPath, atomically: true, encoding: .utf8)
                let res = await Task.detached(priority: .userInitiated) { () -> (ok: Bool, exitCode: Int32, stderr: String) in
                    let p = Process(), errPipe = Pipe()
                    p.executableURL = URL(fileURLWithPath: Self.localTtsCmdPath); p.arguments = [txtPath, wavPath, "0", "1.05"]
                    p.standardOutput = FileHandle.nullDevice; p.standardError = errPipe
                    await MainActor.run { IdeStore.shared.ttsLocalProc = p }
                    defer { try? FileManager.default.removeItem(atPath: txtPath) }
                    do { try p.run() } catch {
                        await MainActor.run { if IdeStore.shared.ttsLocalProc === p { IdeStore.shared.ttsLocalProc = nil } }
                        return (false, -1, error.localizedDescription)
                    }
                    let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
                    p.waitUntilExit()
                    await MainActor.run { if IdeStore.shared.ttsLocalProc === p { IdeStore.shared.ttsLocalProc = nil } }
                    return (p.terminationStatus == 0 && FileManager.default.fileExists(atPath: wavPath), p.terminationStatus, String(decoding: errData, as: UTF8.self))
                }.value
                guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { try? FileManager.default.removeItem(atPath: wavPath); return }
                let wavData = res.ok ? (try? Data(contentsOf: URL(fileURLWithPath: wavPath))) : nil
                try? FileManager.default.removeItem(atPath: wavPath)
                if let wavData, self.playTtsAudio(wavData, session: mySeq) { return }
                let reason = Self.summarizeTtsError(res.stderr, exitCode: res.exitCode)
                NSLog("[Hive TTS] Kokoro local failed (exit %d): %@", res.exitCode, res.stderr.trimmingCharacters(in: .whitespacesAndNewlines))
                localFailureReason = reason
            }
            if !forceSystemVoice && preferVm, let data = await self.apiData("POST", "/api/tts/speak", body: ["text": clean]),
               !Task.isCancelled && self.ttsSessionSeq == mySeq, self.playTtsAudio(data, session: mySeq) {
                if let reason = localFailureReason { self.flash("Kokoro TTS failed (\(reason)) — using server voice") }
                return
            }
            guard !Task.isCancelled && self.ttsSessionSeq == mySeq else { return }
            if let reason = localFailureReason { self.flash("Kokoro TTS failed (\(reason)) — using system voice") }
            Self.macTtsSynth.delegate = MacTtsPlaybackDelegate.shared
            let utt = AVSpeechUtterance(string: String(clean.prefix(3200)))
            utt.rate = AVSpeechUtteranceDefaultSpeechRate * 1.05
            Self.macTtsSynth.speak(utt)
        }
    }

    func speakTaskOutcome(_ item: TaskItem) {
        if ttsSpeaking { stopReadAloud(); return }
        let body = (taskOutcomes[item.id]?.outcome.isEmpty == false ? taskOutcomes[item.id]!.outcome : item.outcome)
        playSpokenText(body.isEmpty ? item.title : "\(item.title). \(body)", label: item.title)
    }

    func ensureDaemonOnWake() async {
        await Task.detached {
            let req = URLRequest(url: URL(string: "http://127.0.0.1:8793/health")!, timeoutInterval: 2.5)
            if (try? await URLSession.shared.data(for: req)) == nil { Self.kickstartDaemonSync(); try? await Task.sleep(for: .milliseconds(1000)) }
        }.value
    }

    func cancelQueuedMessage(_ msgId: Int) {
        guard let tid = selectedChat else { return }
        queuedMessages.removeAll { $0.id == msgId }
        Task { [weak self] in
            guard let self, let r = await self.api("DELETE", "/api/tasks/\(tid)/queue/\(msgId)", timeout: 10) as? [String: Any],
                  let arr = r["queued_messages"] as? [[String: Any]], self.selectedChat == tid else { return }
            self.queuedMessages = arr.map(QueuedMessageItem.init)
        }
    }

    func sendQueuedMessageNow(_ msgId: Int) {
        guard let tid = selectedChat else { return }
        queuedMessages.removeAll { $0.id == msgId }
        Task { [weak self] in
            guard let self else { return }
            if let r = await self.api("POST", "/api/tasks/\(tid)/queue/\(msgId)/send", body: [:], timeout: 15) as? [String: Any],
               let arr = r["queued_messages"] as? [[String: Any]], self.selectedChat == tid { self.queuedMessages = arr.map(QueuedMessageItem.init) }
            self.refreshState(); self.refreshChat()
        }
    }
}
