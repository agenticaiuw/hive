import Foundation

// MARK: - Update Availability Checks, Bundle Trust & Staging Helpers

extension IdeStore {
    nonisolated static func fetchLatestRemoteReleaseSha(timeout: TimeInterval = 8) async -> String? {
        for base in [latestReleaseVersionURL, fallbackReleaseVersionURL] {
            let req = URLRequest(url: cacheBustedURL(base, key: "ts", value: "\(Int(Date().timeIntervalSince1970))"), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: timeout)
            if let (data, resp) = try? await URLSession.shared.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200,
               let sha = validGitSha(String(data: data, encoding: .utf8)) {
                return sha
            }
        }
        return nil
    }

    nonisolated static func gitIsAncestor(repoDir: String, ancestor: String, descendant: String) -> Bool {
        guard let a = validGitSha(ancestor), let d = validGitSha(descendant) else { return false }
        if sameGitSha(a, d) { return true }
        return (try? spawnTool("/usr/bin/git", ["-C", repoDir, "merge-base", "--is-ancestor", a, d], wait: true)) == 0
    }

    nonisolated static func inspectLocalCheckout(repoDir: String) -> (headSha: String?, dirty: Bool, dirtyDate: Date?, repoDirty: Bool) {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return (nil, false, nil, false) }
        let headRes = runSync("/usr/bin/git", ["-C", repoDir, "rev-parse", "--short=12", "HEAD"], cwd: repoDir, pathEnv: "")
        let headSha = headRes.0 ? validGitSha(headRes.1) : nil
        let dirtyRes = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--", "automation/desktop/mac/*.swift", "automation/browser", "automation/desktop/package.sh", "product-design/app/src"], cwd: repoDir, pathEnv: "")
        let dirtyNonEmpty = dirtyRes.0 && !dirtyRes.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let dirtyDates = dirtyRes.0 ? dirtyRes.1.split(whereSeparator: \.isNewline).compactMap { line -> Date? in
            guard line.count > 3 else { return nil }
            let rel = String(line.dropFirst(3)).trimmingCharacters(in: .whitespaces).components(separatedBy: " -> ").last ?? ""
            return (try? FileManager.default.attributesOfItem(atPath: (repoDir as NSString).appendingPathComponent(rel))[.modificationDate]) as? Date
        } : []
        let repoDirty = dirtyNonEmpty || hasUncommittedRepoEdits(repoDir: repoDir)
        return (headSha, !dirtyDates.isEmpty, dirtyDates.max(), repoDirty)
    }

    nonisolated static func isStagedPendingValidAndNewer(pendingPath: String, installedPath: String, runningSha: String?, runningVersion: String?, runningDate: Date?, repoDir: String, hasGit: Bool) -> Bool {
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

    func evaluateLocalAndCachedUpdate() -> (runDate: Date, diskDate: Date?, pendingDate: Date?, runSha: String?, effectiveReadySha: String?, baselineDate: Date, stale: Bool, stagedPending: Bool, newerLocalSource: Bool, localCheckoutNewer: Bool, remoteAvailable: Bool, remoteSha: String?) {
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

    nonisolated static func spawnTool(_ path: String, _ args: [String], extraEnv: [String: String] = [:], wait: Bool = false) throws -> Int32 {
        let p = Process(); p.executableURL = URL(fileURLWithPath: path); p.arguments = args
        if !extraEnv.isEmpty { p.environment = ProcessInfo.processInfo.environment.merging(extraEnv) { _, n in n } }
        p.standardOutput = FileHandle.nullDevice; p.standardError = FileHandle.nullDevice; try p.run()
        if wait { p.waitUntilExit(); return p.terminationStatus }; return 0
    }

    nonisolated static func stageNotarizedApp(from source: String, to pending: String, minExeDate: Date, unnotarizedError: String) -> String? {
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

    nonisolated static func standaloneInstallScript(reopen: Bool) -> String {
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

    nonisolated static func parseBuildPhaseLine(_ line: String) -> String? {
        let t = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard t.hasPrefix("[phase "), let end = t.firstIndex(of: "]") else { return nil }
        let msg = t[t.index(after: end)...].trimmingCharacters(in: .whitespacesAndNewlines)
        return msg.isEmpty ? nil : "\(t[...end]) \(msg)"
    }

    nonisolated final class BuildLineState: @unchecked Sendable {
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

    nonisolated static func hasUncommittedRepoEdits(repoDir: String) -> Bool {
        guard FileManager.default.fileExists(atPath: repoDir + "/.git") else { return false }
        let res = runSync("/usr/bin/git", ["-C", repoDir, "status", "--porcelain", "--untracked-files=no"], cwd: repoDir, pathEnv: "")
        return res.0 && !res.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}
