import Foundation

// MARK: - Mac Update Phase, Version Selection & Pure Policy Helpers

extension IdeStore {
    enum MacUpdatePhase: Equatable { case upToDate, available, readyToRestart }
    enum InstallSourceChoice: Equatable { case buildLocal, stageLocalApp, staged, downloadRemote(String), none }
    enum BuildFailureFallback: Equatable { case staged, downloadRemote(String), none }
    nonisolated static var pendingUpdateBundlePath: String { NSHomeDirectory() + "/.config/hive/pending-update/Hive.app" }
    nonisolated static let latestReleaseVersionURL = URL(string: "https://hive-releases.pages.dev/latest/version")!
    nonisolated static let latestReleaseZipURL = URL(string: "https://hive-releases.pages.dev/latest/Hive-Mac.zip")!
    nonisolated static let fallbackReleaseVersionURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/version")!
    nonisolated static let fallbackReleaseZipURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.zip")!
    nonisolated static let remoteCheckInterval: TimeInterval = 120, localCheckoutCheckInterval: TimeInterval = 30
    static var remoteReleaseSha: String? = nil, localCheckoutSha: String? = nil, localCheckoutDirtyMacSwift = false, localCheckoutDirtyMacSwiftDate: Date? = nil, localCheckoutRepoDirty = false, localCheckoutIsAncestor = false, lastInstallError: String? = nil
    static var remoteReleaseIsAncestor = false, remoteAncestorTargetSha: String? = nil, localCheckoutAncestorTargetSha: String? = nil, lastRemoteReleaseCheck: Date = .distantPast, remoteCheckInFlight = false, lastLocalCheckoutCheck: Date = .distantPast, localCheckoutCheckInFlight = false, acceptedStagedWhileDirty = false, acceptedStagedFallbackSha: String? = nil
    static var pendingTrustKey = "", pendingTrusted = true, pendingAncKey = "", pendingIsAncestor = false, sourceTrustKey = "", sourceTrusted = false, sourceAncKey = "", sourceIsAncestor = false, trustCheckInFlight = false

    nonisolated static func macUpdatePhase(staleOnDisk: Bool, stagedPending: Bool, newerSourceAvailable: Bool) -> MacUpdatePhase {
        newerSourceAvailable ? .available : ((staleOnDisk || stagedPending) ? .readyToRestart : .upToDate)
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

    nonisolated static func bundleShortVersion(at bundlePath: String) -> String? {
        let p = NSDictionary(contentsOfFile: (bundlePath as NSString).appendingPathComponent("Contents/Info.plist"))
        let s = ((p?["CFBundleShortVersionString"] as? String) ?? (p?["CFBundleVersion"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return s.isEmpty ? nil : s
    }

    nonisolated static func compareBundleVersions(_ a: String?, _ b: String?) -> ComparisonResult? {
        guard let sa = a?.trimmingCharacters(in: .whitespacesAndNewlines), !sa.isEmpty,
              let sb = b?.trimmingCharacters(in: .whitespacesAndNewlines), !sb.isEmpty else { return nil }
        let rawA = sa.split(separator: "."), rawB = sb.split(separator: "."), pa = rawA.compactMap { Int($0) }, pb = rawB.compactMap { Int($0) }
        guard !pa.isEmpty, !pb.isEmpty, pa.count == rawA.count, pb.count == rawB.count else { return nil }
        for i in 0..<max(pa.count, pb.count) {
            let va = i < pa.count ? pa[i] : 0, vb = i < pb.count ? pb[i] : 0
            if va != vb { return va > vb ? .orderedDescending : .orderedAscending }
        }
        return .orderedSame
    }

    nonisolated static func effectiveReadySha(runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool) -> String? {
        if stagedPending { return validGitSha(pendingSha) ?? (staleOnDisk ? validGitSha(diskSha) : nil) ?? validGitSha(runningSha) }
        return staleOnDisk ? (validGitSha(diskSha) ?? validGitSha(runningSha)) : validGitSha(runningSha)
    }

    nonisolated static func isNotarizedAndStapled(at path: String) -> Bool {
        let spctlOk = (try? spawnTool("/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", path], wait: true)) == 0
        return spctlOk && ((try? spawnTool("/usr/bin/xcrun", ["stapler", "validate", path], wait: true)) == 0)
    }

    nonisolated static func ensureMinExeDate(at bundlePath: String, minDate: Date) {
        let exe = bundlePath + "/Contents/MacOS/HiveIDE"
        if (((try? FileManager.default.attributesOfItem(atPath: exe)[.modificationDate]) as? Date) ?? .distantPast) < minDate { try? FileManager.default.setAttributes([.modificationDate: minDate], ofItemAtPath: exe) }
    }

    nonisolated private static func isCandidateNewer(_ candidate: String?, runningSha: String?, diskSha: String?, pendingSha: String?, staleOnDisk: Bool, stagedPending: Bool, isAncestor: Bool) -> Bool {
        guard let cand = validGitSha(candidate), !isAncestor,
              let base = effectiveReadySha(runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending) ?? validGitSha(runningSha),
              !sameGitSha(base, cand) else { return false }
        return !sameGitSha(runningSha, cand)
    }

    nonisolated static func isLocalCheckoutNewer(runningSha: String?, checkoutSha: String?, pendingSha: String?, stagedPending: Bool, dirtyMacSwift: Bool, dirtyDate: Date?, baselineDate: Date, hasBuildScript: Bool, checkoutIsAncestor: Bool = false, diskSha: String? = nil, staleOnDisk: Bool = false) -> Bool {
        guard hasBuildScript else { return false }
        if dirtyMacSwift, let d = dirtyDate, d.timeIntervalSince(baselineDate) > 5 { return true }
        return isCandidateNewer(checkoutSha, runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending, isAncestor: checkoutIsAncestor)
    }

    nonisolated static func isRemoteReleaseNewer(runningSha: String?, remoteSha: String?, pendingSha: String?, stagedPending: Bool, staleOnDisk: Bool, newerLocalSource: Bool, remoteAlreadyAncestor: Bool = false, diskSha: String? = nil) -> Bool {
        isCandidateNewer(remoteSha, runningSha: runningSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: staleOnDisk, stagedPending: stagedPending, isAncestor: remoteAlreadyAncestor)
    }

    nonisolated static func isStagedPendingNewerThanInstalled(pendingValid: Bool, pendingSha: String?, pendingVersion: String?, pendingDate: Date?, installedSha: String?, installedVersion: String?, installedDate: Date?, runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, pendingIsAncestorOfInstalled: Bool = false) -> Bool {
        guard pendingValid else { return false }
        let baseVer = installedVersion ?? runningVersion, baseSha = validGitSha(installedSha) ?? validGitSha(runningSha), baseDate = installedDate ?? runningDate ?? .distantPast
        if let cmp = compareBundleVersions(pendingVersion, baseVer), cmp != .orderedSame { return cmp == .orderedDescending }
        if let pSha = validGitSha(pendingSha), let bSha = baseSha, !sameGitSha(pSha, bSha) { return !pendingIsAncestorOfInstalled }
        return pendingDate.map { $0.timeIntervalSince(baseDate) > 5 } ?? false
    }

    nonisolated static func shouldPruneStalePending(pendingExists: Bool, pendingValid: Bool, pendingSha: String?, pendingVersion: String?, pendingDate: Date?, installedSha: String?, installedVersion: String?, installedDate: Date?, runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, pendingIsAncestorOfInstalled: Bool = false) -> Bool {
        guard pendingExists else { return false }
        return !isStagedPendingNewerThanInstalled(pendingValid: pendingValid, pendingSha: pendingSha, pendingVersion: pendingVersion, pendingDate: pendingDate, installedSha: installedSha, installedVersion: installedVersion, installedDate: installedDate, runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, pendingIsAncestorOfInstalled: pendingIsAncestorOfInstalled)
    }

    nonisolated static func selectNewestInstallSource(
        effectiveReadySha: String?, baselineDate: Date, remoteSha: String?, remAncReady: Bool,
        checkoutSha: String?, headAncReady: Bool, remAncHead: Bool, headAncRem: Bool,
        dirtyDate: Date?, hasBuildScript: Bool, localAppSha: String?, localAppDate: Date?,
        remAncApp: Bool, headAncApp: Bool,
        repoIsDirty: Bool = false, stagedPendingValidNewer: Bool = false, appAncReady: Bool = false
    ) -> InstallSourceChoice {
        let rem = validGitSha(remoteSha), head = validGitSha(checkoutSha), appSha = validGitSha(localAppSha), ready = validGitSha(effectiveReadySha)
        let appNewer = localAppDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false
        let appAhead = appNewer && appSha != nil && !appAncReady && !sameGitSha(ready, appSha)
        let dirtyNewer = dirtyDate.map { $0.timeIntervalSince(baselineDate) > 5 && $0.timeIntervalSince(localAppDate ?? .distantPast) > 5 } ?? false
        let remNewer = rem.map { !remAncReady && !sameGitSha(ready, $0) } ?? false
        let isDirty = repoIsDirty || dirtyDate != nil
        if isDirty {
            if let rem, remNewer { return (appSha != nil && (sameGitSha(appSha, rem) || remAncApp) && !dirtyNewer) ? .stageLocalApp : .downloadRemote(rem) }
            if appAhead { return .stageLocalApp }
            if stagedPendingValidNewer { return .staged }
        }
        if dirtyNewer && hasBuildScript { return .buildLocal }
        let headNewer = head.map { !headAncReady && !sameGitSha(ready, $0) } ?? false
        let headAhead = head.map { h in rem.map { !sameGitSha(h, $0) && !headAncRem && remAncHead } ?? headNewer } ?? false
        if headAhead && headNewer, let head {
            if appSha != nil && (sameGitSha(appSha, head) || headAncApp) && !dirtyNewer { return .stageLocalApp }
            if hasBuildScript { return .buildLocal }
        }
        if let rem, remNewer { return (appSha != nil && (sameGitSha(appSha, rem) || remAncApp) && !dirtyNewer) ? .stageLocalApp : .downloadRemote(rem) }
        if appNewer && !appAncReady && ((dirtyDate.map { (localAppDate?.timeIntervalSince($0) ?? -.greatestFiniteMagnitude) >= -5 } ?? false) || !sameGitSha(ready, appSha)) { return .stageLocalApp }
        if stagedPendingValidNewer { return .staged }
        return .none
    }

    nonisolated static func fallbackRemoteReleaseSha(forceLocalBuild: Bool, failedChoice: InstallSourceChoice, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool) -> String? {
        guard !forceLocalBuild, failedChoice == .buildLocal, let rem = validGitSha(remoteSha), !remAncReady, !sameGitSha(effectiveReadySha, rem) else { return nil }; return rem
    }
    nonisolated static func fallbackAfterLocalBuildFailure(forceLocalBuild: Bool, failedChoice: InstallSourceChoice, stagedPendingValidNewer: Bool, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool) -> BuildFailureFallback {
        guard !forceLocalBuild, failedChoice == .buildLocal else { return .none }
        return stagedPendingValidNewer ? .staged : (fallbackRemoteReleaseSha(forceLocalBuild: forceLocalBuild, failedChoice: failedChoice, effectiveReadySha: effectiveReadySha, remoteSha: remoteSha, remAncReady: remAncReady).map(BuildFailureFallback.downloadRemote) ?? .none)
    }
    nonisolated static func downloadedReleaseRejection(unpackedSha: String?, unpackedVersion: String?, unpackedDate: Date?, installedSha: String?, installedVersion: String?, installedDate: Date?, runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, unpackedIsAncestorOfInstalled: Bool = false) -> String? {
        if isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: unpackedSha, pendingVersion: unpackedVersion, pendingDate: unpackedDate, installedSha: installedSha, installedVersion: installedVersion, installedDate: installedDate, runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, pendingIsAncestorOfInstalled: unpackedIsAncestorOfInstalled) { return nil }
        let dl = [unpackedVersion, unpackedSha.map { String($0.prefix(7)) }].compactMap { $0 }.joined(separator: " / "), cur = [installedVersion ?? runningVersion, (validGitSha(installedSha) ?? validGitSha(runningSha)).map { String($0.prefix(7)) }].compactMap { $0 }.joined(separator: " / ")
        return "Downloaded release (\(dl.isEmpty ? "unknown" : dl)) is not newer than installed Hive (\(cur.isEmpty ? "current" : cur)) — remote release archive is stale"
    }

    nonisolated static func isUpdateFailureDetail(_ detail: String) -> Bool {
        detail.hasPrefix("Install failed") || detail.hasPrefix("Local build failed")
    }

    nonisolated static func effectiveUpdateDetail(phase: MacUpdatePhase, defaultDetail: String, lastInstallError: String?) -> String {
        if phase == .available, let err = lastInstallError, !err.isEmpty { return err }
        return defaultDetail
    }

    nonisolated static func updateInstallProgressLabel(detail: String) -> String {
        let low = detail.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if low.hasPrefix("building") || low.hasPrefix("[phase ") { return "Building local update…" }
        if low.hasPrefix("downloading") || low.contains("falling back to github release") { return "Downloading update…" }
        return "Installing…"
    }

    nonisolated static func writeUpdateBuildLog(_ output: String, to logPath: String) {
        let dir = (logPath as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        try? output.write(toFile: logPath, atomically: true, encoding: .utf8)
    }

    nonisolated static func extractBuildErrorLine(from output: String) -> String {
        let lines = output.split(whereSeparator: \.isNewline).map { String($0).replacingOccurrences(of: "\u{001B}\\[[0-9;]*[A-Za-z]", with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let isCodeErr: (String) -> Bool = { $0.hasPrefix("error[E") || $0.range(of: #"^[^|"'`]+:\d+(:\d+)?: error\[E"#, options: .regularExpression) != nil }
        let isPlainErr: (String) -> Bool = { $0.lowercased().hasPrefix("error:") || $0.range(of: #"^[^|"'`\s][^|"'`]*: error:\s"#, options: [.regularExpression, .caseInsensitive]) != nil }
        let isGeneric: (String) -> Bool = { l in
            let low = l.lowercased()
            return ["error: could not compile", "error: aborting due to", "error: build failed", "error: process didn't exit successfully", "error: failed to compile"].contains { low.hasPrefix($0) } || low == "** build failed **"
        }
        let picked = lines.first { (isCodeErr($0) || isPlainErr($0)) && !isGeneric($0) } ?? lines.first { isCodeErr($0) || isPlainErr($0) } ?? lines.first { $0.lowercased().hasPrefix("fatal:") } ?? lines.last ?? "build failed"
        return picked.count > 120 ? String(picked.prefix(119)) + "…" : picked
    }

    nonisolated static func formatLocalBuildFailure(output: String, hasLocalWipEdits: Bool, writeLogTo logPath: String? = nil) -> String {
        if let logPath { writeUpdateBuildLog(output, to: logPath) }
        let summary = extractBuildErrorLine(from: output)
        let prefix = hasLocalWipEdits ? "Local build failed (~/hive has uncommitted edits)" : "Local build failed"
        return "\(prefix): \(summary) — log: ~/.config/hive/last-update-build.log"
    }

    nonisolated static func readInstallMeta(at path: String = NSHomeDirectory() + "/.config/hive/last-install-meta") -> (ver: String?, sha: String?, installedAt: Date?) {
        guard let raw = try? String(contentsOfFile: path, encoding: .utf8) else { return (nil, nil, nil) }
        var ver: String? = nil, sha: String? = nil, ts: Date? = nil
        for line in raw.split(whereSeparator: \.isNewline) {
            let p = line.split(separator: "=", maxSplits: 1); guard p.count == 2 else { continue }
            let k = p[0].trimmingCharacters(in: .whitespaces), v = p[1].trimmingCharacters(in: .whitespaces)
            if k == "ver", !v.isEmpty { ver = v } else if k == "sha" { sha = validGitSha(v) } else if k == "installed_at", let s = TimeInterval(v) { ts = Date(timeIntervalSince1970: s) }
        }
        return (ver, sha, ts)
    }

    nonisolated static func cacheBustedURL(_ base: URL, key: String, value: String) -> URL {
        var comps = URLComponents(url: base, resolvingAgainstBaseURL: false)
        comps?.queryItems = [URLQueryItem(name: key, value: value)]
        return comps?.url ?? base
    }

    /// Non-contradictory Settings subtitle for Hive for Mac: never displays "Up to date" alongside
    /// "New version available" / "Installing…" / "Restart ready", and omits redundant copy when up to date.
    nonisolated static func settingsUpdateSubtitle(available: Bool, installing: Bool, needsRestart: Bool, detail: String) -> String {
        let clean = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        let saysUpToDate = clean.lowercased().hasPrefix("up to date") || clean.lowercased() == "up to date"
        if installing { return (!clean.isEmpty && !saysUpToDate) ? clean : "Installing update…" }
        if available { return (!clean.isEmpty && !saysUpToDate) ? clean : "" }
        if needsRestart { return (!clean.isEmpty && !saysUpToDate) ? clean : "Restart Hive to finish updating" }
        return ""
    }
}
