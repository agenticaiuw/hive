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
    enum InstallSourceChoice: Equatable { case buildLocal, stageLocalApp, staged, downloadRemote(String), none }
    enum BuildFailureFallback: Equatable { case staged, downloadRemote(String), none }
    nonisolated static var pendingUpdateBundlePath: String { NSHomeDirectory() + "/.config/hive/pending-update/Hive.app" }
    nonisolated static let latestReleaseVersionURL = URL(string: "https://hive-releases.pages.dev/latest/version")!
    nonisolated static let latestReleaseZipURL = URL(string: "https://hive-releases.pages.dev/latest/Hive-Mac.zip")!
    nonisolated static let fallbackReleaseVersionURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/version")!
    nonisolated static let fallbackReleaseZipURL = URL(string: "https://github.com/agenticaiuw/hive/releases/download/latest/Hive-Mac.zip")!
    nonisolated static let remoteCheckInterval: TimeInterval = 120, localCheckoutCheckInterval: TimeInterval = 30
    static var remoteReleaseSha: String? = nil, localCheckoutSha: String? = nil, localCheckoutDirtyMacSwift = false, localCheckoutDirtyMacSwiftDate: Date? = nil, localCheckoutRepoDirty = false, localCheckoutIsAncestor = false, lastInstallError: String? = nil
    private static var remoteReleaseIsAncestor = false, remoteAncestorTargetSha: String? = nil, localCheckoutAncestorTargetSha: String? = nil, lastRemoteReleaseCheck: Date = .distantPast, remoteCheckInFlight = false, lastLocalCheckoutCheck: Date = .distantPast, localCheckoutCheckInFlight = false, acceptedStagedWhileDirty = false, acceptedStagedFallbackSha: String? = nil
    private static var pendingTrustKey = "", pendingTrusted = true, pendingAncKey = "", pendingIsAncestor = false, sourceTrustKey = "", sourceTrusted = false, sourceAncKey = "", sourceIsAncestor = false, trustCheckInFlight = false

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

    nonisolated private static func ensureMinExeDate(at bundlePath: String, minDate: Date) {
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

    nonisolated static func fallbackRemoteReleaseSha(
        forceLocalBuild: Bool, failedChoice: InstallSourceChoice, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool
    ) -> String? {
        guard !forceLocalBuild, failedChoice == .buildLocal,
              let rem = validGitSha(remoteSha), !remAncReady,
              !sameGitSha(effectiveReadySha, rem) else { return nil }
        return rem
    }

    nonisolated static func fallbackAfterLocalBuildFailure(forceLocalBuild: Bool, failedChoice: InstallSourceChoice, stagedPendingValidNewer: Bool, effectiveReadySha: String?, remoteSha: String?, remAncReady: Bool) -> BuildFailureFallback {
        guard !forceLocalBuild, failedChoice == .buildLocal else { return .none }
        if stagedPendingValidNewer { return .staged }
        return fallbackRemoteReleaseSha(forceLocalBuild: forceLocalBuild, failedChoice: failedChoice, effectiveReadySha: effectiveReadySha, remoteSha: remoteSha, remAncReady: remAncReady).map(BuildFailureFallback.downloadRemote) ?? .none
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

    nonisolated private static func cacheBustedURL(_ base: URL, key: String, value: String) -> URL {
        var comps = URLComponents(url: base, resolvingAgainstBaseURL: false)
        comps?.queryItems = [URLQueryItem(name: key, value: value)]
        return comps?.url ?? base
    }

    nonisolated private static func fetchLatestRemoteReleaseSha(timeout: TimeInterval = 8) async -> String? {
        for base in [latestReleaseVersionURL, fallbackReleaseVersionURL] {
            let req = URLRequest(url: cacheBustedURL(base, key: "ts", value: "\(Int(Date().timeIntervalSince1970))"), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
            if let (data, resp) = try? await URLSession.shared.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200,
               let sha = validGitSha(String(data: data, encoding: .utf8)) {
                return sha
            }
        }
        return nil
    }

    nonisolated private static func gitIsAncestor(repoDir: String, ancestor: String, descendant: String) -> Bool {
        guard let a = validGitSha(ancestor), let d = validGitSha(descendant) else { return false }
        if sameGitSha(a, d) { return true }
        return (try? spawnTool("/usr/bin/git", ["-C", repoDir, "merge-base", "--is-ancestor", a, d], wait: true)) == 0
    }

    nonisolated private static func inspectLocalCheckout(repoDir: String) -> (headSha: String?, dirty: Bool, dirtyDate: Date?, repoDirty: Bool) {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return (nil, false, nil, false) }
        let headRes = runSync("/usr/bin/git", ["-C", repoDir, "rev-parse", "--short=12", "HEAD"], cwd: repoDir, pathEnv: "")
        let headSha = headRes.0 ? validGitSha(headRes.1) : nil
        let dirtyRes = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--", "automation/desktop/mac/*.swift", "automation/browser", "automation/desktop/package.sh"], cwd: repoDir, pathEnv: "")
        let dirtyNonEmpty = dirtyRes.0 && !dirtyRes.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let dirtyDates = dirtyRes.0 ? dirtyRes.1.split(whereSeparator: \.isNewline).compactMap { line -> Date? in
            guard line.count > 3 else { return nil }
            let rel = String(line.dropFirst(3)).trimmingCharacters(in: .whitespaces).components(separatedBy: " -> ").last ?? ""
            return (try? FileManager.default.attributesOfItem(atPath: (repoDir as NSString).appendingPathComponent(rel))[.modificationDate]) as? Date
        } : []
        let repoDirty = dirtyNonEmpty || hasUncommittedRepoEdits(repoDir: repoDir)
        return (headSha, !dirtyDates.isEmpty, dirtyDates.max(), repoDirty)
    }

    nonisolated private static func isStagedPendingValidAndNewer(pendingPath: String, installedPath: String, runningSha: String?, runningVersion: String?, runningDate: Date?, repoDir: String, hasGit: Bool) -> Bool {
        let fm = FileManager.default, pendingExe = pendingPath + "/Contents/MacOS/HiveIDE"
        guard fm.fileExists(atPath: pendingPath), fm.fileExists(atPath: pendingExe), isNotarizedAndStapled(at: pendingPath) else { return false }
        let exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let pSha = bundleGitSha(at: pendingPath), dSha = bundleGitSha(at: installedPath), baseSha = validGitSha(dSha) ?? validGitSha(runningSha)
        let pAnc = hasGit && pSha != nil && baseSha != nil && !sameGitSha(pSha, baseSha) && gitIsAncestor(repoDir: repoDir, ancestor: pSha!, descendant: baseSha!)
        return isStagedPendingNewerThanInstalled(pendingValid: true, pendingSha: pSha, pendingVersion: bundleShortVersion(at: pendingPath), pendingDate: exeDate(pendingExe), installedSha: dSha, installedVersion: bundleShortVersion(at: installedPath), installedDate: exeDate(installedPath + "/Contents/MacOS/HiveIDE"), runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, pendingIsAncestorOfInstalled: pAnc)
    }

    private func refreshBundleTrustIfNeeded(pendingPath: String, pKey: String, pSha: String?, sourcePath: String, sKey: String, sSha: String?, baseSha: String?) {
        let fm = FileManager.default, repoDir = NSHomeDirectory() + "/hive", pAncKey = "\(pSha ?? "")|\(baseSha ?? "")", sAncKey = "\(sSha ?? "")|\(baseSha ?? "")"
        let needP = !pKey.isEmpty && (Self.pendingTrustKey != pKey || Self.pendingAncKey != pAncKey), needS = !sKey.isEmpty && (Self.sourceTrustKey != sKey || Self.sourceAncKey != sAncKey)
        guard (needP || needS), !Self.trustCheckInFlight else { return }
        Self.trustCheckInFlight = true
        Task.detached(priority: .utility) {
            let hasGit = fm.fileExists(atPath: repoDir + "/.git")
            let anc: (String?) -> Bool = { s in hasGit && s != nil && baseSha != nil && !Self.sameGitSha(s, baseSha) && Self.gitIsAncestor(repoDir: repoDir, ancestor: s!, descendant: baseSha!) }
            let pTrust = needP ? Self.isNotarizedAndStapled(at: pendingPath) : false, pAnc = needP ? anc(pSha) : false
            let sTrust = needS ? Self.isNotarizedAndStapled(at: sourcePath) : false, sAnc = needS ? anc(sSha) : false
            await MainActor.run { [weak self] in
                Self.trustCheckInFlight = false
                if needP { Self.pendingTrustKey = pKey; Self.pendingTrusted = pTrust; Self.pendingAncKey = pAncKey; Self.pendingIsAncestor = pAnc }
                if needS { Self.sourceTrustKey = sKey; Self.sourceTrusted = sTrust; Self.sourceAncKey = sAncKey; Self.sourceIsAncestor = sAnc }
                _ = self?.evaluateLocalAndCachedUpdate()
            }
        }
    }

    private func evaluateLocalAndCachedUpdate() -> (runDate: Date, diskDate: Date?, pendingDate: Date?, runSha: String?, effectiveReadySha: String?, baselineDate: Date, stale: Bool, stagedPending: Bool, newerLocalSource: Bool, localCheckoutNewer: Bool, remoteAvailable: Bool, remoteSha: String?) {
        let fm = FileManager.default, exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
        let diskPath = "/Applications/Hive.app", sourcePath = NSHomeDirectory() + "/hive/target/Hive.app", pendingPath = Self.pendingUpdateBundlePath
        let rawRunDate = exeDate(Bundle.main.executableURL?.path ?? diskPath + "/Contents/MacOS/HiveIDE") ?? .distantPast
        let runSha = Self.validGitSha(Bundle.main.object(forInfoDictionaryKey: "HiveGitSha") as? String), runVer = Self.bundleShortVersion(at: Bundle.main.bundlePath)
        let meta = Self.readInstallMeta(), metaOk = meta.installedAt != nil && (meta.ver == nil || meta.ver == runVer) && (meta.sha == nil || Self.sameGitSha(meta.sha, runSha))
        let runDate = metaOk ? max(rawRunDate, meta.installedAt!) : rawRunDate
        let diskDate = exeDate(diskPath + "/Contents/MacOS/HiveIDE"), diskSha = Self.bundleGitSha(at: diskPath), diskVer = Self.bundleShortVersion(at: diskPath)
        let pendingExe = pendingPath + "/Contents/MacOS/HiveIDE", pendingExists = fm.fileExists(atPath: pendingExe)
        let pendingDate = exeDate(pendingExe), pendingSha = Self.bundleGitSha(at: pendingPath), pendingVer = Self.bundleShortVersion(at: pendingPath)
        let sourceExe = sourcePath + "/Contents/MacOS/HiveIDE", sourceDate = exeDate(sourceExe), sourceSha = Self.bundleGitSha(at: sourcePath), sourceVer = Self.bundleShortVersion(at: sourcePath)
        let stale = VoiceEngine.isExecutableStaleOnDisk()
        let baseSha = Self.validGitSha(diskSha) ?? runSha
        let pKey = pendingExists ? "\(pendingSha ?? "")|\(pendingVer ?? "")|\(Int(pendingDate?.timeIntervalSince1970 ?? 0))" : ""
        let sKey = fm.fileExists(atPath: sourceExe) ? "\(sourceSha ?? "")|\(sourceVer ?? "")|\(Int(sourceDate?.timeIntervalSince1970 ?? 0))" : ""
        refreshBundleTrustIfNeeded(pendingPath: pendingPath, pKey: pKey, pSha: pendingSha, sourcePath: sourcePath, sKey: sKey, sSha: sourceSha, baseSha: baseSha)
        let pTrusted = pendingExists && (Self.pendingTrustKey == pKey ? Self.pendingTrusted : true)
        let pAnc = Self.pendingAncKey == "\(pendingSha ?? "")|\(baseSha ?? "")" ? Self.pendingIsAncestor : false
        let stagedPending = Self.isStagedPendingNewerThanInstalled(pendingValid: pTrusted, pendingSha: pendingSha, pendingVersion: pendingVer, pendingDate: pendingDate, installedSha: diskSha, installedVersion: diskVer, installedDate: diskDate, runningSha: runSha, runningVersion: runVer, runningDate: runDate, pendingIsAncestorOfInstalled: pAnc)
        if !macUpdateInstalling, pendingExists, Self.pendingTrustKey == pKey, Self.shouldPruneStalePending(pendingExists: true, pendingValid: Self.pendingTrusted, pendingSha: pendingSha, pendingVersion: pendingVer, pendingDate: pendingDate, installedSha: diskSha, installedVersion: diskVer, installedDate: diskDate, runningSha: runSha, runningVersion: runVer, runningDate: runDate, pendingIsAncestorOfInstalled: pAnc) {
            try? fm.removeItem(atPath: (pendingPath as NSString).deletingLastPathComponent)
        }
        let readySha = Self.effectiveReadySha(runningSha: runSha, diskSha: diskSha, pendingSha: pendingSha, staleOnDisk: stale, stagedPending: stagedPending)
        let readyVer = stagedPending ? (pendingVer ?? (stale ? diskVer : runVer)) : (stale ? (diskVer ?? runVer) : runVer)
        let baselineDate = max(runDate, stagedPending ? (pendingDate ?? .distantPast) : .distantPast, stale ? (diskDate ?? .distantPast) : .distantPast)
        let hasPkg = fm.fileExists(atPath: NSHomeDirectory() + "/hive/automation/desktop/package.sh"), checkoutSha = Self.localCheckoutSha
        let repoDirty = Self.localCheckoutRepoDirty || Self.localCheckoutDirtyMacSwift
        let sTrusted = Self.sourceTrustKey == sKey && Self.sourceTrusted, sAnc = Self.sourceAncKey == "\(sourceSha ?? "")|\(readySha ?? "")" && Self.sourceIsAncestor
        let sourceNewerVer = Self.compareBundleVersions(sourceVer, readyVer) == .orderedDescending
        let sourceNewerSha = sourceSha != nil && !Self.sameGitSha(sourceSha, readySha) && !sAnc
        let newerLocalSource = sTrusted && (sourceNewerVer || ((sourceDate.map { $0.timeIntervalSince(baselineDate) > 5 } ?? false) && sourceNewerSha))
        let checkoutAncestor = Self.localCheckoutIsAncestor && Self.sameGitSha(Self.localCheckoutAncestorTargetSha, readySha)
        let remoteAncestor = Self.remoteReleaseIsAncestor && Self.sameGitSha(Self.remoteAncestorTargetSha, readySha)
        let localCheckoutNewer = !repoDirty && Self.isLocalCheckoutNewer(runningSha: runSha, checkoutSha: checkoutSha, pendingSha: pendingSha, stagedPending: stagedPending, dirtyMacSwift: false, dirtyDate: nil, baselineDate: baselineDate, hasBuildScript: hasPkg, checkoutIsAncestor: checkoutAncestor, diskSha: diskSha, staleOnDisk: stale)
        let remoteSha = Self.remoteReleaseSha
        let remoteAvailable = Self.isRemoteReleaseNewer(runningSha: runSha, remoteSha: remoteSha, pendingSha: pendingSha, stagedPending: stagedPending, staleOnDisk: stale, newerLocalSource: newerLocalSource, remoteAlreadyAncestor: remoteAncestor, diskSha: diskSha)
        if !stagedPending || !repoDirty { Self.acceptedStagedWhileDirty = false }
        if !stagedPending || !Self.sameGitSha(Self.acceptedStagedFallbackSha, checkoutSha) { Self.acceptedStagedFallbackSha = nil }
        let phase = Self.macUpdatePhase(staleOnDisk: stale, stagedPending: stagedPending, newerSourceAvailable: newerLocalSource || localCheckoutNewer || remoteAvailable)
        let oldAvailable = macUpdateAvailable, oldRestart = macUpdateNeedsRestart, oldStaged = macUpdateStaged, oldDetail = macUpdateDetail
        let nextAvailable = phase == .available, nextStaged = stagedPending && phase == .readyToRestart, nextRestart = phase == .readyToRestart
        if macUpdateAvailable != nextAvailable { macUpdateAvailable = nextAvailable }
        if macUpdateStaged != nextStaged { macUpdateStaged = nextStaged }
        if macUpdateNeedsRestart != nextRestart { macUpdateNeedsRestart = nextRestart }
        let defaultDetail: String
        if phase == .readyToRestart {
            Self.lastInstallError = nil
            defaultDetail = stale && !stagedPending ? "Update installed on disk — restart Hive when ready" : "Installed — restart Hive when ready (or applies on next quit)"
        } else if remoteAvailable, let sha = remoteSha, (!localCheckoutNewer || Self.sameGitSha(sha, checkoutSha)) { defaultDetail = stagedPending ? "Newer GitHub release (\(sha.prefix(7))) supersedes staged update — installs without restarting" : "New GitHub release (\(sha.prefix(7))) — installs without restarting" }
        else if localCheckoutNewer { defaultDetail = checkoutSha.map { "Local checkout (\($0.prefix(7))) is newer — builds, notarizes, and stages locally" } ?? "Local checkout has updates — builds, notarizes, and stages locally" }
        else if newerLocalSource { let fmt = DateFormatter(); fmt.dateFormat = "h:mm a"; defaultDetail = "New build ready (\(fmt.string(from: sourceDate ?? Date()))) — installs without restarting" }
        else { Self.lastInstallError = nil; defaultDetail = "Up to date" }
        if !macUpdateInstalling {
            let nextDetail = Self.effectiveUpdateDetail(phase: phase, defaultDetail: defaultDetail, lastInstallError: Self.lastInstallError)
            if macUpdateDetail != nextDetail { macUpdateDetail = nextDetail }
        }
        if oldAvailable != macUpdateAvailable || oldRestart != macUpdateNeedsRestart || oldStaged != macUpdateStaged || oldDetail != macUpdateDetail { NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
        return (runDate, diskDate, pendingDate, runSha, readySha, baselineDate, stale, stagedPending, newerLocalSource, localCheckoutNewer, remoteAvailable, remoteSha)
    }

    private func refreshLocalCheckoutStatusIfDue(targetSha: String?, force: Bool = false) {
        let repoDir = NSHomeDirectory() + "/hive", now = Date()
        let targetChanged = Self.localCheckoutSha != nil && !Self.sameGitSha(Self.localCheckoutAncestorTargetSha, targetSha)
        guard FileManager.default.fileExists(atPath: repoDir + "/.git"), !Self.localCheckoutCheckInFlight,
              force || targetChanged || now.timeIntervalSince(Self.lastLocalCheckoutCheck) >= Self.localCheckoutCheckInterval else { return }
        Self.lastLocalCheckoutCheck = now; Self.localCheckoutCheckInFlight = true
        Task.detached(priority: .utility) {
            let info = Self.inspectLocalCheckout(repoDir: repoDir)
            let isAncestor = info.headSha != nil && targetSha != nil && !Self.sameGitSha(info.headSha, targetSha)
                && Self.gitIsAncestor(repoDir: repoDir, ancestor: info.headSha!, descendant: targetSha!)
            await MainActor.run { [weak self] in
                Self.localCheckoutCheckInFlight = false; Self.lastLocalCheckoutCheck = Date()
                Self.localCheckoutSha = info.headSha; Self.localCheckoutIsAncestor = isAncestor; Self.localCheckoutAncestorTargetSha = targetSha
                Self.localCheckoutDirtyMacSwift = info.dirty; Self.localCheckoutDirtyMacSwiftDate = info.dirtyDate; Self.localCheckoutRepoDirty = info.repoDirty
                _ = self?.evaluateLocalAndCachedUpdate()
            }
        }
    }

    func refreshMacUpdateAvailability(announce: Bool = false) {
        let local = evaluateLocalAndCachedUpdate()
        let targetSha = local.effectiveReadySha ?? local.runSha
        refreshLocalCheckoutStatusIfDue(targetSha: targetSha, force: announce)
        let now = Date()
        let targetChanged = local.remoteSha != nil && !Self.sameGitSha(Self.remoteAncestorTargetSha, targetSha)
        let due = targetSha != nil && !Self.remoteCheckInFlight && (targetChanged || now.timeIntervalSince(Self.lastRemoteReleaseCheck) >= Self.remoteCheckInterval)
        guard announce || due else { return }
        if announce { flash("Checking GitHub Releases…") }
        Self.lastRemoteReleaseCheck = now; Self.remoteCheckInFlight = true
        Task.detached(priority: .utility) {
            let fetchedSha = await Self.fetchLatestRemoteReleaseSha()
            let repoDir = NSHomeDirectory() + "/hive"
            let isAncestor = (fetchedSha != nil && targetSha != nil && FileManager.default.fileExists(atPath: repoDir + "/.git"))
                && Self.gitIsAncestor(repoDir: repoDir, ancestor: fetchedSha!, descendant: targetSha!)
            await MainActor.run { [weak self] in
                Self.remoteCheckInFlight = false; Self.lastRemoteReleaseCheck = Date()
                if let rem = fetchedSha { Self.remoteReleaseSha = rem; Self.remoteReleaseIsAncestor = isAncestor; Self.remoteAncestorTargetSha = targetSha }
                guard let self else { return }
                _ = self.evaluateLocalAndCachedUpdate()
                if announce { self.flash(fetchedSha == nil && !self.macUpdateAvailable && !self.macUpdateNeedsRestart ? "Couldn’t reach GitHub Releases" : self.macUpdateDetail) }
            }
        }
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

    func flushAllDraftsSynchronously() {
        let k = sessionDraftKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if !k.isEmpty, !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { uiDrafts[k] = input; uiDraftTimestamps[k] = Int64(Date().timeIntervalSince1970 * 1000) }
        persistDraftsToDefaultsNow(); persistDraftFiles(); DurableOutboxStore.shared.persist(); defaults.synchronize()
    }

    nonisolated private static func spawnTool(_ path: String, _ args: [String], extraEnv: [String: String] = [:], wait: Bool = false) throws -> Int32 {
        let p = Process(); p.executableURL = URL(fileURLWithPath: path); p.arguments = args
        if !extraEnv.isEmpty { p.environment = ProcessInfo.processInfo.environment.merging(extraEnv) { _, n in n } }
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run()
        if wait { p.waitUntilExit(); return p.terminationStatus }; return 0
    }

    nonisolated private static func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String) -> String? {
        let fm = FileManager.default, pendingDir = (pending as NSString).deletingLastPathComponent
        do {
            guard isNotarizedAndStapled(at: source) else { return unnotarizedError }
            let tmp = pendingDir + "/.Hive.app.tmp.\(ProcessInfo.processInfo.processIdentifier)"
            try? fm.createDirectory(atPath: pendingDir, withIntermediateDirectories: true); try? fm.removeItem(atPath: tmp)
            if try spawnTool("/usr/bin/ditto", ["--noqtn", source, tmp], wait: true) != 0 { try? fm.removeItem(atPath: tmp); return "Couldn’t stage Hive.app update" }
            ensureMinExeDate(at: tmp, minDate: minExeDate)
            try? fm.removeItem(atPath: pending); try fm.moveItem(atPath: tmp, toPath: pending)
            return nil
        } catch { return "Install failed: \(error.localizedDescription)" }
    }

    nonisolated private static func standaloneInstallScript(reopen: Bool) -> String {
        let reopenCmd = reopen ? "open /Applications/Hive.app; " : ""
        let lsreg = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
        let expected = "/Applications/Hive.app/Contents/PlugIns/Safari.appex"
        let trustCheck = "/usr/sbin/spctl -a -t exec -vv \"$1\" >/dev/null 2>&1 && /usr/bin/xcrun stapler validate \"$1\" >/dev/null 2>&1 || exit 1"
        let pruneSafari = "tab=$(printf \"\\t\"); /usr/bin/pluginkit -m -v -i app.hive.mac.safari 2>/dev/null | while IFS= read -r line; do p=${line##*\"$tab\"}; case \"$p\" in /*.appex) [ \"$p\" != \"\(expected)\" ] && /usr/bin/pluginkit -r \"$p\" >/dev/null 2>&1 || true ;; esac; done"
        let regSafari = "if [ -d \"\(expected)\" ]; then /usr/bin/pluginkit -a \"\(expected)\" >/dev/null 2>&1 || true; /usr/bin/pluginkit -e use -i app.hive.mac.safari >/dev/null 2>&1 || true; fi"
        let metaWrite = "mkdir -p \"$HOME/.config/hive\" && printf \"ver=%s\\nsha=%s\\ninstalled_at=%s\\n\" \"$(/usr/libexec/PlistBuddy -c \"Print :CFBundleShortVersionString\" /Applications/Hive.app/Contents/Info.plist 2>/dev/null || true)\" \"$(/usr/libexec/PlistBuddy -c \"Print :HiveGitSha\" /Applications/Hive.app/Contents/Info.plist 2>/dev/null || true)\" \"$(date +%s)\" > \"$HOME/.config/hive/last-install-meta\" 2>/dev/null || true"
        // Keep zero single quotes inside this string because callers embed it inside `/bin/sh -c ...`.
        return "sleep 0.6; for _ in $(seq 1 60); do pgrep -x HiveIDE >/dev/null || break; sleep 0.1; done; pgrep -x HiveIDE >/dev/null && exit 3; \(trustCheck); staged=\"/Applications/.Hive.app.staging.$$\"; old=\"/Applications/.Hive.app.old.$$\"; rm -rf \"$staged\" \"$old\"; /usr/bin/ditto --noqtn \"$1\" \"$staged\" || exit 1; ([ ! -d /Applications/Hive.app ] || mv /Applications/Hive.app \"$old\") && mv \"$staged\" /Applications/Hive.app || { [ -d \"$old\" ] && [ ! -d /Applications/Hive.app ] && mv \"$old\" /Applications/Hive.app; rm -rf \"$staged\"; exit 1; }; \"\(lsreg)\" -u /Applications/Hive.app.new >/dev/null 2>&1 || true; \"\(lsreg)\" -u \"$1\" >/dev/null 2>&1 || true; rm -rf \"$old\" /Applications/Hive.app.new /Applications/.Hive.app.* \"$HOME/.config/hive/pending-update\"; \(metaWrite); \"\(lsreg)\" -f /Applications/Hive.app >/dev/null 2>&1 || true; \(pruneSafari); \(regSafari); \(reopenCmd)launchctl kickstart -k \"gui/$(id -u)/app.hive.daemon\" >/dev/null 2>&1 || true"
    }

    nonisolated private static func parseBuildPhaseLine(_ line: String) -> String? {
        let t = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("[phase "), let end = t.firstIndex(of: "]") else { return nil }
        let msg = t[t.index(after: end)...].trimmingCharacters(in: .whitespacesAndNewlines)
        return msg.isEmpty ? nil : "\(t[...end]) \(msg)"
    }

    nonisolated private final class BuildLineState: @unchecked Sendable {
        private let lock = NSLock()
        private var buf = "", fullLog = ""
        func append(_ text: String, parse: (String) -> String?) -> [String] {
            var emit: [String] = []
            lock.lock(); fullLog += text; buf += text
            let parts = buf.components(separatedBy: .newlines); buf = parts.last ?? ""
            for raw in parts.dropLast() { let s = raw.trimmingCharacters(in: .whitespacesAndNewlines); if !s.isEmpty, let ph = parse(s) { emit.append(ph) } }
            lock.unlock(); return emit
        }
        func finish(_ tail: String) -> String { lock.lock(); fullLog += tail; let out = fullLog; lock.unlock(); return out }
    }

    nonisolated private static func hasUncommittedRepoEdits(repoDir: String) -> Bool {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return false }
        let res = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--untracked-files=no"], cwd: repoDir, pathEnv: "")
        return res.0 && !res.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    nonisolated private static func downloadAndStageRemoteRelease(sha: String, to pending: String, minExeDate: Date) async -> String? {
        let fm = FileManager.default
        let dlDir = NSTemporaryDirectory() + "hive-release-\(UUID().uuidString)", zipPath = dlDir + "/Hive-Mac.zip", unpackDir = dlDir + "/unpacked"
        defer { try? fm.removeItem(atPath: dlDir) }
        do {
            try fm.createDirectory(atPath: unpackDir, withIntermediateDirectories: true)
            var downloadedTempURL: URL? = nil
            for base in [latestReleaseZipURL, fallbackReleaseZipURL] {
                if let (tempURL, resp) = try? await URLSession.shared.download(for: URLRequest(url: cacheBustedURL(base, key: "v", value: sha), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 180)),
                   (resp as? HTTPURLResponse)?.statusCode == 200 {
                    downloadedTempURL = tempURL
                    break
                }
            }
            guard let tempURL = downloadedTempURL else { throw NSError(domain: "HiveUpdate", code: 1, userInfo: [NSLocalizedDescriptionKey: "Couldn’t download Hive release"]) }
            try fm.moveItem(at: tempURL, to: URL(fileURLWithPath: zipPath))
            guard try spawnTool("/usr/bin/ditto", ["-x", "-k", zipPath, unpackDir], wait: true) == 0 else { throw NSError(domain: "HiveUpdate", code: 2, userInfo: [NSLocalizedDescriptionKey: "Couldn’t unpack downloaded Hive update"]) }
            let unpackedApp = unpackDir + "/Hive.app"
            guard fm.fileExists(atPath: unpackedApp) else { throw NSError(domain: "HiveUpdate", code: 3, userInfo: [NSLocalizedDescriptionKey: "Downloaded archive missing Hive.app"]) }
            return stageNotarizedApp(from: unpackedApp, to: pending, minExeDate: minExeDate, unnotarizedError: "Downloaded build failed notarization/stapler verification")
        } catch { return error.localizedDescription }
    }

    nonisolated private static func runLocalFastBuild(home: String, repoDir: String, pkg: String, pending: String, minDate: Date, onProgress: @escaping @Sendable (String) -> Void) -> String? {
        let buildPath = "\(home)/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:\(ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin")"
        let logPath = home + "/.config/hive/last-update-build.log"
        let p = Process(), pipe = Pipe(), state = BuildLineState()
        p.executableURL = URL(fileURLWithPath: "/bin/sh"); p.arguments = [pkg, "mac-fast"]
        p.currentDirectoryURL = URL(fileURLWithPath: FileManager.default.fileExists(atPath: repoDir) ? repoDir : home)
        p.environment = ProcessInfo.processInfo.environment.merging(["PATH": buildPath]) { _, n in n }
        p.standardOutput = pipe; p.standardError = pipe
        pipe.fileHandleForReading.readabilityHandler = { h in
            let chunk = h.availableData; guard !chunk.isEmpty else { return }
            for ph in state.append(String(decoding: chunk, as: UTF8.self), parse: Self.parseBuildPhaseLine) { onProgress(ph) }
        }
        do { try p.run() } catch {
            writeUpdateBuildLog("Failed to launch \(pkg): \(error.localizedDescription)\n", to: logPath)
            return "Local build failed: \(error.localizedDescription)"
        }
        p.waitUntilExit()
        pipe.fileHandleForReading.readabilityHandler = nil
        let fullLog = state.finish(String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self))
        writeUpdateBuildLog(fullLog, to: logPath)
        guard p.terminationStatus == 0 else { return formatLocalBuildFailure(output: fullLog, hasLocalWipEdits: hasUncommittedRepoEdits(repoDir: repoDir)) }
        guard FileManager.default.fileExists(atPath: pending) else { return "Local build failed: finished without staging Hive.app — log: ~/.config/hive/last-update-build.log" }
        guard isNotarizedAndStapled(at: pending) else { return "Local build failed: notarization/stapler verification failed — log: ~/.config/hive/last-update-build.log" }
        ensureMinExeDate(at: pending, minDate: minDate)
        return nil
    }

    private func setUpdateInstalling(_ on: Bool) { macUpdateInstalling = on; NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }

    /// Runs `automation/desktop/package.sh mac-fast` in background to build, notarize, staple, and stage a local update.
    func buildLocalFastMacUpdate() {
        guard FileManager.default.fileExists(atPath: NSHomeDirectory() + "/hive/automation/desktop/package.sh") else { flash("Missing local build script at ~/hive/automation/desktop/package.sh"); return }
        runMacInstall(forceLocalBuild: true)
    }

    /// Install-only: re-checks GitHub Releases and local checkout so clicking Install always stages the strictly newest notarized build.
    func installMacApp() { runMacInstall(forceLocalBuild: false) }

    private func runMacInstall(forceLocalBuild: Bool) {
        guard !macUpdateInstalling else { return }
        Self.lastInstallError = nil
        flushAllDraftsSynchronously()
        let state = evaluateLocalAndCachedUpdate()
        let home = NSHomeDirectory(), repoDir = home + "/hive", pkg = repoDir + "/automation/desktop/package.sh"
        let diskPath = "/Applications/Hive.app", source = repoDir + "/target/Hive.app", pending = Self.pendingUpdateBundlePath
        let runVer = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? (Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String)
        let minDate = max(Date(), state.baselineDate.addingTimeInterval(10)), readySha = state.effectiveReadySha ?? state.runSha
        macUpdateDetail = forceLocalBuild ? "Building and notarizing local Hive update…" : "Checking for newest Hive version…"
        setUpdateInstalling(true); flash(forceLocalBuild ? "Building and notarizing local Hive update in background (Hive will stay open)…" : "Checking for newest Hive version…")
        Task.detached(priority: .userInitiated) { [weak self] in
            let fm = FileManager.default, hasGit = fm.fileExists(atPath: repoDir + "/.git"), hasPkg = fm.fileExists(atPath: pkg)
            var freshRemoteSha: String? = nil, freshRemAncReady = false
            var localRepoDirty = false, localDirtyDate: Date? = nil
            let choice: InstallSourceChoice
            if forceLocalBuild {
                choice = .buildLocal
            } else {
                async let freshRemoteTask = Self.fetchLatestRemoteReleaseSha(timeout: 12)
                let localInfo = Self.inspectLocalCheckout(repoDir: repoDir), remoteSha = await freshRemoteTask
                localRepoDirty = localInfo.repoDirty; localDirtyDate = localInfo.dirtyDate
                let stagedValidNewer = Self.isStagedPendingValidAndNewer(pendingPath: pending, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit)
                let appValid = fm.fileExists(atPath: source) && Self.isNotarizedAndStapled(at: source)
                let appDate = appValid ? ((try? fm.attributesOfItem(atPath: source + "/Contents/MacOS/HiveIDE")[.modificationDate]) as? Date) : nil
                let appSha = appValid ? Self.bundleGitSha(at: source) : nil
                let anc: (String?, String?) -> Bool = { a, d in hasGit && a != nil && d != nil && Self.gitIsAncestor(repoDir: repoDir, ancestor: a!, descendant: d!) }
                let remAncReady = anc(remoteSha, readySha), headAncReady = anc(localInfo.headSha, readySha), appAncReady = anc(appSha, readySha)
                freshRemoteSha = remoteSha; freshRemAncReady = remAncReady
                choice = Self.selectNewestInstallSource(effectiveReadySha: readySha, baselineDate: state.baselineDate, remoteSha: remoteSha, remAncReady: remAncReady, checkoutSha: localInfo.headSha, headAncReady: headAncReady, remAncHead: anc(remoteSha, localInfo.headSha), headAncRem: anc(localInfo.headSha, remoteSha), dirtyDate: localInfo.repoDirty ? nil : (localInfo.dirty ? localInfo.dirtyDate : nil), hasBuildScript: hasPkg, localAppSha: appSha, localAppDate: appDate, remAncApp: anc(remoteSha, appSha), headAncApp: anc(localInfo.headSha, appSha), repoIsDirty: localInfo.repoDirty, stagedPendingValidNewer: stagedValidNewer, appAncReady: appAncReady)
                await MainActor.run { [weak self] in
                    if let rem = remoteSha { Self.remoteReleaseSha = rem; Self.remoteReleaseIsAncestor = remAncReady; Self.remoteAncestorTargetSha = readySha; Self.lastRemoteReleaseCheck = Date() }
                    Self.localCheckoutSha = localInfo.headSha; Self.localCheckoutIsAncestor = headAncReady; Self.localCheckoutAncestorTargetSha = readySha
                    Self.localCheckoutDirtyMacSwift = localInfo.dirty; Self.localCheckoutDirtyMacSwiftDate = localInfo.dirtyDate; Self.localCheckoutRepoDirty = localInfo.repoDirty; Self.lastLocalCheckoutCheck = Date()
                    let msg: String? = switch choice { case .buildLocal: "Building and notarizing newest local Hive update (Hive will stay open)…"; case .stageLocalApp: "Installing newest local Hive build in background (Hive will stay open)…"; case .staged: "Local repo is mid-edit; installing last verified staged update…"; case .downloadRemote(let r): "Downloading Hive \(r.prefix(7)) in background (Hive will stay open)…"; case .none: nil }
                    if let msg { self?.macUpdateDetail = msg; self?.flash(msg); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                }
            }
            let effectiveMinDate = max(minDate, (localDirtyDate ?? .distantPast).addingTimeInterval(10))
            var errMsg: String? = nil, fellBackToRemoteSha: String? = nil, fellBackToStaged = false
            switch choice {
            case .buildLocal:
                let buildErr = Self.runLocalFastBuild(home: home, repoDir: repoDir, pkg: pkg, pending: pending, minDate: effectiveMinDate) { [weak self] phase in
                    let store = self
                    Task { @MainActor in guard store?.macUpdateDetail != phase else { return }; store?.macUpdateDetail = phase; store?.flash(phase); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                }
                if let buildErr {
                    let postInfo = Self.inspectLocalCheckout(repoDir: repoDir)
                    localRepoDirty = localRepoDirty || postInfo.repoDirty
                    let postMinDate = max(effectiveMinDate, (postInfo.dirtyDate ?? .distantPast).addingTimeInterval(10))
                    let postStagedNewer = Self.isStagedPendingValidAndNewer(pendingPath: pending, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit)
                    switch Self.fallbackAfterLocalBuildFailure(forceLocalBuild: forceLocalBuild, failedChoice: choice, stagedPendingValidNewer: postStagedNewer, effectiveReadySha: readySha, remoteSha: freshRemoteSha, remAncReady: freshRemAncReady) {
                    case .staged:
                        let note = postInfo.repoDirty ? "Local repo is mid-edit; installing last verified staged update…" : "Local build failed; installing last verified staged update…"
                        await MainActor.run { [weak self] in self?.macUpdateDetail = note; self?.flash(note); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                        Self.ensureMinExeDate(at: pending, minDate: postMinDate); fellBackToStaged = true
                    case .downloadRemote(let fallbackSha):
                        let note = "Local build failed — falling back to GitHub release \(fallbackSha.prefix(7))…"
                        await MainActor.run { [weak self] in self?.macUpdateDetail = note; self?.flash(note); NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                        if let dlErr = await Self.downloadAndStageRemoteRelease(sha: fallbackSha, to: pending, minExeDate: postMinDate) { errMsg = "\(buildErr); GitHub fallback failed: \(dlErr)" } else { fellBackToRemoteSha = fallbackSha }
                    case .none: errMsg = buildErr
                    }
                }
            case .stageLocalApp: errMsg = Self.stageNotarizedApp(from: source, to: pending, minExeDate: effectiveMinDate, unnotarizedError: "Can’t install unnotarized or unstapled build — run package.sh mac-fast or mac first")
            case .staged: Self.ensureMinExeDate(at: pending, minDate: effectiveMinDate)
            case .downloadRemote(let rem): errMsg = await Self.downloadAndStageRemoteRelease(sha: rem, to: pending, minExeDate: effectiveMinDate)
            case .none: break
            }
            let repoDirtyFinal = localRepoDirty, errFinal = errMsg, remoteFallbackFinal = fellBackToRemoteSha, stagedFallbackFinal = fellBackToStaged
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.setUpdateInstalling(false)
                if choice == .buildLocal { Self.lastRemoteReleaseCheck = .distantPast; Self.lastLocalCheckoutCheck = .distantPast }
                if choice == .none {
                    Self.lastInstallError = nil; _ = self.evaluateLocalAndCachedUpdate()
                    if self.macUpdateNeedsRestart { self.flash("Already staged the newest version — click Restart to Update whenever you’re ready") }
                    else { self.flash("Already up to date") }
                    return
                }
                if let errFinal {
                    let formatted = Self.isUpdateFailureDetail(errFinal) ? errFinal : "Install failed: \(errFinal)"
                    Self.lastInstallError = formatted; _ = self.evaluateLocalAndCachedUpdate()
                    if self.macUpdateDetail != formatted { self.macUpdateDetail = formatted; NotificationCenter.default.post(name: Notification.Name("app.hive.mac.updateState"), object: nil) }
                    self.flash(formatted); return
                }
                Self.lastInstallError = nil
                if repoDirtyFinal && (choice == .staged || stagedFallbackFinal || choice != .buildLocal || remoteFallbackFinal != nil) {
                    Self.localCheckoutRepoDirty = true; Self.acceptedStagedWhileDirty = true
                } else if stagedFallbackFinal { Self.acceptedStagedFallbackSha = Self.localCheckoutSha }
                self.refreshMacUpdateAvailability()
                if choice == .staged || stagedFallbackFinal {
                    self.flash(repoDirtyFinal ? "Local repo is mid-edit — last verified staged update ready; click Restart Hive whenever you’re ready" : "Local build failed — last verified staged update ready; click Restart Hive whenever you’re ready")
                } else if let fallbackSha = remoteFallbackFinal {
                    self.flash(self.macUpdateAvailable ? "Local build failed — staged GitHub release \(fallbackSha.prefix(7)) (local checkout still has unbuilt changes)" : "Local build failed — installed GitHub release \(fallbackSha.prefix(7)); click Restart Hive whenever you’re ready")
                } else {
                    self.flash(self.macUpdateAvailable ? "A newer version appeared — click Install Update again" : "Update installed — click Restart Hive whenever you’re ready")
                }
            }
        }
    }

    /// Explicit user-triggered restart to apply an installed/staged or on-disk update.
    func restartToApplyMacUpdate() {
        guard !applyingUpdateRestart else { return }
        flushAllDraftsSynchronously(); applyingUpdateRestart = true
        let pending = Self.pendingUpdateBundlePath, src = FileManager.default.fileExists(atPath: pending) ? pending : (NSHomeDirectory() + "/hive/target/Hive.app")
        let pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        if FileManager.default.fileExists(atPath: src) {
            let hasPkg = FileManager.default.fileExists(atPath: pkg)
            flash(hasInFlightSends ? "Finishing pending send before restarting Hive…" : "Restarting Hive to apply update…")
            Task { [weak self] in
                guard let self else { return }
                if self.hasInFlightSends { _ = await self.waitForInFlightSends(maxWaitSeconds: 4.0) }
                self.flushAllDraftsSynchronously()
                _ = await self.api("POST", "/api/approvals/resolve-event", body: ["event": "restart_hive", "detail": "Owner clicked Restart Hive to apply installed update"], timeout: 3)
                do {
                    if hasPkg { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.4; HIVE_APPROVE_RESTART=1 /bin/sh \"$1\" mac-install \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, src, logPath], extraEnv: ["HIVE_APPROVE_RESTART": "1"]) }
                    else { _ = try Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: true))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", src, logPath]) }
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
                } catch { self.applyingUpdateRestart = false; self.flash("Restart failed: \(error.localizedDescription)") }
            }
            return
        }
        if VoiceEngine.isExecutableStaleOnDisk(), FileManager.default.fileExists(atPath: "/Applications/Hive.app") {
            flash(hasInFlightSends ? "Finishing pending send before restarting Hive…" : "Restarting Hive…")
            Task { [weak self] in
                guard let self else { return }
                if self.hasInFlightSends { _ = await self.waitForInFlightSends(maxWaitSeconds: 4.0) }
                self.flushAllDraftsSynchronously()
                _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.5; open /Applications/Hive.app' </dev/null >/dev/null 2>&1 &"])
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { AppDelegate.quitCompletely() }
            }
            return
        }
        applyingUpdateRestart = false
    }

    func applyStagedUpdateOnQuitIfPending() {
        guard !applyingUpdateRestart else { return }
        let pending = Self.pendingUpdateBundlePath, pkg = NSHomeDirectory() + "/hive/automation/desktop/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        guard FileManager.default.fileExists(atPath: pending) else { return }
        if FileManager.default.fileExists(atPath: pkg) { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.8; /bin/sh \"$1\" mac-install --if-closed \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, pending, logPath]) }
        else { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: false))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", pending, logPath]) }
    }

    private static var powerReportEpoch: Int = 0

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
        Task.detached(priority: .userInitiated) { [weak self] in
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
