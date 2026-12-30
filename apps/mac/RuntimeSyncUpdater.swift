import Foundation

// MARK: - Mac Update Download, Local Fast Build, Install & Restart Execution

extension IdeStore {
    nonisolated private static func downloadAndStageRemoteRelease(sha: String, to pending: String, minExeDate: Date, installedPath: String = "/Applications/Hive.app", runningSha: String? = nil, runningVersion: String? = nil, runningDate: Date? = nil, repoDir: String = "", hasGit: Bool = false) async -> String? {
        let fm = FileManager.default, dlDir = NSTemporaryDirectory() + "hive-release-\(UUID().uuidString)", zipPath = dlDir + "/Hive-Mac.zip", unpackDir = dlDir + "/unpacked"
        defer { try? fm.removeItem(atPath: dlDir) }
        do {
            try fm.createDirectory(atPath: unpackDir, withIntermediateDirectories: true)
            var downloadedTempURL: URL? = nil
            for base in [latestReleaseZipURL, fallbackReleaseZipURL] {
                if let (tempURL, resp) = try? await URLSession.shared.download(for: URLRequest(url: cacheBustedURL(base, key: "v", value: sha), cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 180)),
                   (resp as? HTTPURLResponse)?.statusCode == 200 { downloadedTempURL = tempURL; break }
            }
            guard let tempURL = downloadedTempURL else { throw NSError(domain: "HiveUpdate", code: 1, userInfo: [NSLocalizedDescriptionKey: "Couldn’t download Hive release"]) }
            try fm.moveItem(at: tempURL, to: URL(fileURLWithPath: zipPath))
            guard try spawnTool("/usr/bin/ditto", ["-x", "-k", zipPath, unpackDir], wait: true) == 0 else { throw NSError(domain: "HiveUpdate", code: 2, userInfo: [NSLocalizedDescriptionKey: "Couldn’t unpack downloaded Hive update"]) }
            let unpackedApp = unpackDir + "/Hive.app"
            guard fm.fileExists(atPath: unpackedApp) else { throw NSError(domain: "HiveUpdate", code: 3, userInfo: [NSLocalizedDescriptionKey: "Downloaded archive missing Hive.app"]) }
            let exeDate: (String) -> Date? = { (try? fm.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
            let uSha = bundleGitSha(at: unpackedApp), dSha = bundleGitSha(at: installedPath), baseSha = validGitSha(dSha) ?? validGitSha(runningSha)
            let uAnc = hasGit && uSha != nil && baseSha != nil && !sameGitSha(uSha, baseSha) && gitIsAncestor(repoDir: repoDir, ancestor: uSha!, descendant: baseSha!)
            if let staleErr = downloadedReleaseRejection(unpackedSha: uSha, unpackedVersion: bundleShortVersion(at: unpackedApp), unpackedDate: exeDate(unpackedApp + "/Contents/MacOS/HiveIDE"), installedSha: dSha, installedVersion: bundleShortVersion(at: installedPath), installedDate: exeDate(installedPath + "/Contents/MacOS/HiveIDE"), runningSha: runningSha, runningVersion: runningVersion, runningDate: runningDate, unpackedIsAncestorOfInstalled: uAnc) { return staleErr }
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

    /// Runs `apps/mac/package.sh mac-fast` in background to build, notarize, staple, and stage a local update.
    func buildLocalFastMacUpdate() {
        guard FileManager.default.fileExists(atPath: NSHomeDirectory() + "/hive/apps/mac/package.sh") else { flash("Missing local build script at ~/hive/apps/mac/package.sh"); return }
        runMacInstall(forceLocalBuild: true)
    }

    /// Install-only: re-checks GitHub Releases and local checkout so clicking Install always stages the strictly newest notarized build.
    func installMacApp() { runMacInstall(forceLocalBuild: false) }

    private func runMacInstall(forceLocalBuild: Bool) {
        guard !macUpdateInstalling else { return }
        Self.lastInstallError = nil
        flushAllDraftsSynchronously()
        let state = evaluateLocalAndCachedUpdate()
        let home = NSHomeDirectory(), repoDir = home + "/hive", pkg = repoDir + "/apps/mac/package.sh"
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
                        if let dlErr = await Self.downloadAndStageRemoteRelease(sha: fallbackSha, to: pending, minExeDate: postMinDate, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit) { errMsg = "\(buildErr); GitHub fallback failed: \(dlErr)" } else { fellBackToRemoteSha = fallbackSha }
                    case .none: errMsg = buildErr
                    }
                }
            case .stageLocalApp: errMsg = Self.stageNotarizedApp(from: source, to: pending, minExeDate: effectiveMinDate, unnotarizedError: "Can’t install unnotarized or unstapled build — run package.sh mac-fast or mac first")
            case .staged: Self.ensureMinExeDate(at: pending, minDate: effectiveMinDate)
            case .downloadRemote(let rem): errMsg = await Self.downloadAndStageRemoteRelease(sha: rem, to: pending, minExeDate: effectiveMinDate, installedPath: diskPath, runningSha: state.runSha, runningVersion: runVer, runningDate: state.runDate, repoDir: repoDir, hasGit: hasGit)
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
        let pkg = NSHomeDirectory() + "/hive/apps/mac/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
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
        let pending = Self.pendingUpdateBundlePath, pkg = NSHomeDirectory() + "/hive/apps/mac/package.sh", logPath = NSHomeDirectory() + "/.config/hive/last-install.log"
        guard FileManager.default.fileExists(atPath: pending) else { return }
        if FileManager.default.fileExists(atPath: pkg) { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c 'sleep 0.8; /bin/sh \"$1\" mac-install --if-closed \"$2\" >\"$3\" 2>&1' _ \"$1\" \"$2\" \"$3\" </dev/null >/dev/null 2>&1 &", "_", pkg, pending, logPath]) }
        else { _ = try? Self.spawnTool("/bin/sh", ["-c", "nohup /bin/sh -c '\(Self.standaloneInstallScript(reopen: false))' _ \"$1\" >\"$2\" 2>&1 </dev/null &", "_", pending, logPath]) }
    }
}
