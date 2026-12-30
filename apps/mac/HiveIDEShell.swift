import AppKit
import Darwin
import Foundation

// MARK: - Single-Instance Lock, Self-Install & Safari Extension Registration

@_silgen_name("proc_pidpath")
func hiveProcPidPath(_ pid: Int32, _ buffer: UnsafeMutableRawPointer, _ bufferSize: UInt32) -> Int32
@_silgen_name("flock")
private func hiveFlock(_ fd: Int32, _ operation: Int32) -> Int32

enum HiveInstance {
    enum Action: Equatable { case launch, focusExisting, replaceExisting }

    static let installedApp = "/Applications/Hive.app"
    static func shouldStartInBackground(arguments: [String]) -> Bool { arguments.contains("--background") || arguments.contains("--replace") }
    static func shouldSelfInstall(bundlePath: String, home: String = NSHomeDirectory()) -> Bool {
        let p = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        guard p.hasSuffix(".app"), p != installedApp else { return false }
        return p.contains("/AppTranslocation/") || ["/Volumes/", home + "/Downloads/", home + "/Desktop/"].contains(where: { p.hasPrefix($0) })
    }
    static func resolveDuplicate(replace: Bool, myBundlePath: String, myExecutablePath: String, otherExecutablePaths: [String]) -> Action {
        guard !otherExecutablePaths.isEmpty else { return .launch }
        if replace { return .replaceExisting }
        let myBundle = URL(fileURLWithPath: myBundlePath).standardizedFileURL.path, myExe = URL(fileURLWithPath: myExecutablePath).standardizedFileURL.path
        let others = otherExecutablePaths.map { $0.isEmpty ? "" : URL(fileURLWithPath: $0).standardizedFileURL.path }
        if others.allSatisfy({ $0 == myExe }) || (myBundle != installedApp && others.contains(where: { $0.hasPrefix(installedApp + "/") })) { return .focusExisting }
        return .replaceExisting
    }
    private static var instanceLockFd: Int32 = -1
    static var lockDirectory: String { (NSHomeDirectory() as NSString).appendingPathComponent(".config/hive") }
    static func openLockFile(_ path: String) -> Int32 {
        try? FileManager.default.createDirectory(atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
        return Darwin.open(path, O_CREAT | O_RDWR | O_CLOEXEC, mode_t(0o600))
    }
    static func readPid(from fd: Int32) -> Int32? {
        guard fd >= 0 else { return nil }; Darwin.lseek(fd, 0, SEEK_SET)
        var buf = [UInt8](repeating: 0, count: 64); let n = Darwin.read(fd, &buf, buf.count); guard n > 0 else { return nil }
        guard let pid = Int32(String(decoding: buf.prefix(n), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)), pid > 0 else { return nil }
        return pid
    }
    static func writePid(_ pid: Int32, to fd: Int32) {
        guard fd >= 0 else { return }; Darwin.ftruncate(fd, 0); Darwin.lseek(fd, 0, SEEK_SET)
        let bytes = Array("\(pid)\n".utf8); _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, bytes.count) }
    }
    static func tryAcquireInstanceLock(at path: String, pid: Int32 = ProcessInfo.processInfo.processIdentifier) -> (acquired: Bool, fd: Int32, holderPid: Int32?) {
        let fd = openLockFile(path); guard fd >= 0 else { return (true, -1, nil) }
        if hiveFlock(fd, LOCK_EX | LOCK_NB) == 0 { writePid(pid, to: fd); return (true, fd, nil) }
        return (false, fd, readPid(from: fd))
    }
    private static func executablePath(forPid pid: Int32) -> String {
        var buf = [CChar](repeating: 0, count: 4096); let cap = UInt32(buf.count - 1)
        let len = buf.withUnsafeMutableBytes { hiveProcPidPath(pid, $0.baseAddress!, cap) }
        return len > 0 ? String(cString: buf) : ""
    }
    private static func executablePath(for app: NSRunningApplication) -> String {
        let p = executablePath(forPid: app.processIdentifier)
        return !p.isEmpty ? p : (app.executableURL?.standardizedFileURL.path ?? app.bundleURL?.standardizedFileURL.path ?? "")
    }
    @discardableResult
    static func installToApplicationsIfNeeded() -> Bool {
        let here = Bundle.main.bundleURL.standardizedFileURL; guard shouldSelfInstall(bundlePath: here.path) else { return false }
        let dest = URL(fileURLWithPath: installedApp), staged = URL(fileURLWithPath: "/Applications/.Hive.app.staging"), fm = FileManager.default
        try? fm.removeItem(at: staged)
        let copy = Process(); copy.executableURL = URL(fileURLWithPath: "/usr/bin/ditto"); copy.arguments = ["--noqtn", here.path, staged.path]
        guard (try? copy.run()) != nil else { return false }; copy.waitUntilExit()
        guard copy.terminationStatus == 0 else { try? fm.removeItem(at: staged); return false }
        // Stop any existing installed HiveIDE BEFORE replacing /Applications/Hive.app so macOS tccd never sees ENOENT on a live process vnode.
        let me = ProcessInfo.processInfo.processIdentifier
        if let bid = Bundle.main.bundleIdentifier {
            for other in NSRunningApplication.runningApplications(withBundleIdentifier: bid) where other.processIdentifier != me && !other.isTerminated {
                if executablePath(for: other).hasPrefix(installedApp + "/") {
                    other.terminate()
                    for _ in 0..<25 where !other.isTerminated { Thread.sleep(forTimeInterval: 0.08) }
                    if !other.isTerminated { other.forceTerminate() }
                }
            }
        }
        do {
            if fm.fileExists(atPath: dest.path) { _ = try fm.replaceItemAt(dest, withItemAt: staged, backupItemName: nil, options: [.usingNewMetadataOnly]) }
            else { try fm.moveItem(at: staged, to: dest) }
        } catch { try? fm.removeItem(at: staged); return false }
        registerSafariExtension(in: dest.path)
        let open = Process(); open.executableURL = URL(fileURLWithPath: "/usr/bin/open"); open.arguments = ["-g", "-n", dest.path, "--args", "--replace", "--background"]
        guard (try? open.run()) != nil else { return false }; open.waitUntilExit(); guard open.terminationStatus == 0 else { return false }
        if here.path.hasPrefix("/Volumes/") {
            let d = Process(); d.executableURL = URL(fileURLWithPath: "/bin/sh"); d.arguments = ["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet", here.deletingLastPathComponent().path]; try? d.run()
        }
        return true
    }
    private static let safariRegisterQueue = DispatchQueue(label: "app.hive.safari-register", qos: .utility)
    private static let lsregisterPath = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    // @synthesis: upgrade Safari extension registration to pure repair parser + lsregister parent cleanup + 60s read-only watchdog probe.
    static func parentAppBundle(for appexPath: String) -> String? {
        var cur = URL(fileURLWithPath: appexPath).standardizedFileURL.deletingLastPathComponent()
        var fallbackApp: String? = nil
        while cur.path != "/" && !cur.path.isEmpty {
            if cur.lastPathComponent == "Contents" {
                let parent = cur.deletingLastPathComponent().standardizedFileURL.path
                return (!parent.isEmpty && parent != installedApp) ? parent : nil
            }
            if fallbackApp == nil && cur.pathExtension == "app" { fallbackApp = cur.path }
            let next = cur.deletingLastPathComponent()
            if next.path == cur.path { break }
            cur = next
        }
        return fallbackApp.flatMap { (!$0.isEmpty && $0 != installedApp) ? $0 : nil }
    }
    static func safariExtensionNeedsRepair(pluginkitOutput: String, expectedPath: String = installedApp + "/Contents/PlugIns/Safari.appex") -> (needsRepair: Bool, stalePaths: [String]) {
        let want = URL(fileURLWithPath: expectedPath).standardizedFileURL.path
        var entryCount = 0, canonicalEnabled = 0
        var stale: [String] = [], seen: Set<String> = []
        for rawLine in pluginkitOutput.split(whereSeparator: \.isNewline) {
            let line = String(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { continue }
            var extracted: String? = nil
            if let tabIdx = line.lastIndex(of: "\t") {
                let cand = String(line[line.index(after: tabIdx)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if cand.hasPrefix("/"), cand.hasSuffix(".appex") { extracted = cand }
            } else if let spRange = line.range(of: " /") {
                let cand = String(line[line.index(after: spRange.lowerBound)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if cand.hasPrefix("/"), cand.hasSuffix(".appex") { extracted = cand }
            }
            guard extracted != nil || line.contains("app.hive.mac.safari") else { continue }
            entryCount += 1
            let enabled = line.hasPrefix("+")
            if let path = extracted {
                let std = URL(fileURLWithPath: path).standardizedFileURL.path
                if std == want {
                    if enabled { canonicalEnabled += 1 }
                } else if seen.insert(std).inserted {
                    stale.append(std)
                }
            }
        }
        let healthy = entryCount == 1 && canonicalEnabled == 1 && stale.isEmpty
        return (!healthy, stale)
    }
    static func staleSafariExtensionPaths(pluginkitOutput: String, expectedPath: String = installedApp + "/Contents/PlugIns/Safari.appex") -> [String] {
        safariExtensionNeedsRepair(pluginkitOutput: pluginkitOutput, expectedPath: expectedPath).stalePaths
    }
    private static func runQuiet(_ exe: String, _ args: [String], captureStdout: Bool = false) -> String {
        let p = Process(); p.executableURL = URL(fileURLWithPath: exe); p.arguments = args
        let pipe = captureStdout ? Pipe() : nil
        p.standardOutput = pipe ?? FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return "" }
        let out = pipe.map { String(decoding: $0.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self) } ?? ""
        p.waitUntilExit()
        return out
    }
    private static func repairSafariExtensionRegistration(bundlePath: String, appexPath: String, stalePaths: [String]) {
        for stale in stalePaths {
            _ = runQuiet("/usr/bin/pluginkit", ["-r", stale])
            if let parent = parentAppBundle(for: stale) { _ = runQuiet(lsregisterPath, ["-u", parent]) }
        }
        _ = runQuiet(lsregisterPath, ["-f", bundlePath])
        _ = runQuiet("/usr/bin/pluginkit", ["-a", appexPath])
        _ = runQuiet("/usr/bin/pluginkit", ["-e", "use", "-i", "app.hive.mac.safari"])
    }
    static func ensureSafariExtensionRegisteredIfNeeded(in bundlePath: String = installedApp) {
        let stdBundle = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        let appex = (stdBundle as NSString).appendingPathComponent("Contents/PlugIns/Safari.appex")
        guard stdBundle == installedApp, FileManager.default.fileExists(atPath: appex) else { return }
        safariRegisterQueue.async {
            let listed = runQuiet("/usr/bin/pluginkit", ["-m", "-v", "-i", "app.hive.mac.safari"], captureStdout: true)
            let check = safariExtensionNeedsRepair(pluginkitOutput: listed, expectedPath: appex)
            guard check.needsRepair else { return }
            repairSafariExtensionRegistration(bundlePath: stdBundle, appexPath: appex, stalePaths: check.stalePaths)
        }
    }
    static func registerSafariExtension(in bundlePath: String = Bundle.main.bundleURL.standardizedFileURL.path) {
        let stdBundle = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        let appex = (stdBundle as NSString).appendingPathComponent("Contents/PlugIns/Safari.appex")
        guard stdBundle == installedApp, FileManager.default.fileExists(atPath: appex) else { return }
        safariRegisterQueue.async {
            let fm = FileManager.default, staleBundle = installedApp + ".new"
            if fm.fileExists(atPath: staleBundle) {
                let staleAppex = staleBundle + "/Contents/PlugIns/Safari.appex"
                if fm.fileExists(atPath: staleAppex) { _ = runQuiet("/usr/bin/pluginkit", ["-r", staleAppex]) }
                _ = runQuiet(lsregisterPath, ["-u", staleBundle])
                try? fm.removeItem(atPath: staleBundle)
            }
            let listed = runQuiet("/usr/bin/pluginkit", ["-m", "-v", "-i", "app.hive.mac.safari"], captureStdout: true)
            let stale = staleSafariExtensionPaths(pluginkitOutput: listed, expectedPath: appex)
            repairSafariExtensionRegistration(bundlePath: stdBundle, appexPath: appex, stalePaths: stale)
        }
    }
    static func enforceSingleInstance() {
        let me = ProcessInfo.processInfo.processIdentifier
        let launchFd = openLockFile((lockDirectory as NSString).appendingPathComponent("ide-launch.lock"))
        if launchFd >= 0 { _ = hiveFlock(launchFd, LOCK_EX) }
        defer { if launchFd >= 0 { Darwin.close(launchFd) } }
        let bid = Bundle.main.bundleIdentifier ?? ""
        let others = bid.isEmpty ? [] : NSRunningApplication.runningApplications(withBundleIdentifier: bid).filter { $0.processIdentifier != me && !$0.isTerminated }
        let lock = tryAcquireInstanceLock(at: (lockDirectory as NSString).appendingPathComponent("ide.lock"), pid: me)
        var acquired = lock.acquired
        let holderPid = (!acquired ? lock.holderPid : nil).flatMap { ($0 != me && Darwin.kill($0, 0) == 0) ? $0 : nil }
        if acquired && others.isEmpty { instanceLockFd = lock.fd; return }
        var otherPaths = others.map { executablePath(for: $0) }
        if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) { otherPaths.append(executablePath(forPid: hp)) }
        if otherPaths.isEmpty { otherPaths.append(Bundle.main.executablePath ?? "") }
        switch resolveDuplicate(replace: CommandLine.arguments.contains("--replace"), myBundlePath: Bundle.main.bundleURL.path, myExecutablePath: Bundle.main.executablePath ?? "", otherExecutablePaths: otherPaths) {
        case .launch:
            if acquired { instanceLockFd = lock.fd; return }
            if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0)
        case .focusExisting:
            if !shouldStartInBackground(arguments: CommandLine.arguments) {
                DistributedNotificationCenter.default().postNotificationName(.init("app.hive.mac.showWindow"), object: nil, userInfo: nil, deliverImmediately: true)
                if let target = others.first(where: { executablePath(for: $0).hasPrefix(installedApp + "/") }) ?? others.first ?? holderPid.flatMap({ NSRunningApplication(processIdentifier: $0) }), target.activationPolicy == .regular { target.activate(options: []) }
            }
            if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0)
        case .replaceExisting:
            DistributedNotificationCenter.default().postNotificationName(.init("app.hive.mac.quitForReplace"), object: "\(me)", userInfo: nil, deliverImmediately: true)
            for app in others { _ = app.terminate() }
            if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) { _ = Darwin.kill(hp, SIGTERM) }
            let deadline = Date().addingTimeInterval(2.5)
            while Date() < deadline {
                if !acquired && lock.fd >= 0 && hiveFlock(lock.fd, LOCK_EX | LOCK_NB) == 0 { acquired = true }
                if acquired && others.allSatisfy(\.isTerminated) { break }
                Thread.sleep(forTimeInterval: 0.05)
            }
            for app in others where !app.isTerminated { _ = app.forceTerminate() }
            if !acquired, let hp = holderPid { _ = Darwin.kill(hp, SIGKILL) }
            let killDeadline = Date().addingTimeInterval(1.5)
            while Date() < killDeadline {
                if !acquired && lock.fd >= 0 && hiveFlock(lock.fd, LOCK_EX | LOCK_NB) == 0 { acquired = true }
                if acquired && others.allSatisfy(\.isTerminated) { break }
                Thread.sleep(forTimeInterval: 0.05)
            }
            if acquired { writePid(me, to: lock.fd); instanceLockFd = lock.fd } else { if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0) }
        }
    }
}
