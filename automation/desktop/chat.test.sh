#!/bin/sh
# Exercise all kept native macOS capabilities (HiveInstance, AppDelegate, EventKit, VoiceEngine, QuickBar,
# ApprovalsHUD, AntigravityBridge, DurableOutbox, IdeStore background sync, HiveWebShell + HiveWebBridge) headlessly.
set -eu
cd "$(dirname "$0")/../.."
testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT INT TERM
for f in automation/desktop/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/ChatTests.swift" <<'SWIFT'
import AppKit
import Foundation
import SQLite3
import SwiftUI

@main
struct ChatTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        let suite = "hive-mac-native-tests-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }

        // 1. Safe JSON encoding (Models.swift)
        precondition(safeJSONData(42) == nil && safeJSONData(NSNull()) == nil && safeJSONString(["bad": Double.nan, "ok": true])?.contains("\"ok\":true") == true, "safeJSONData/safeJSONString must strip NaN and reject non-container roots")

        // 2. EventKit Apple Calendar/Reminder tagging (HiveIDE.swift)
        let evTag1 = tagHiveAppleItem(title: "Team standup", notes: "Zoom link")
        let evTag2 = tagHiveAppleItem(title: "[Hive] Already tagged", notes: "Details\nCreated by Hive")
        let evTag3 = tagHiveAppleItem(title: "Hive: Exam", notes: "Hive exam id: 99")
        precondition(evTag1.0 == "[Hive] Team standup" && evTag1.1 == "Zoom link\nCreated by Hive", "tagHiveAppleItem must tag untagged items")
        precondition(evTag2.0 == "[Hive] Already tagged" && evTag2.1 == "Details\nCreated by Hive", "tagHiveAppleItem must not double-tag")
        precondition(evTag3.0 == "Hive: Exam" && evTag3.1 == "Hive exam id: 99", "tagHiveAppleItem must preserve existing Hive prefix and marker")

        // 3. Single-instance lock, self-install, background launch, and duplicate resolution (HiveIDE.swift)
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/Volumes/Install Hive/Hive.app", home: "/Users/you"), "DMG bundle must self-install")
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/private/var/folders/x/AppTranslocation/123/d/Hive.app", home: "/Users/you"), "Translocated bundle must self-install")
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/Users/you/Downloads/Hive.app", home: "/Users/you"), "Downloads bundle must self-install")
        precondition(!HiveInstance.shouldSelfInstall(bundlePath: "/Applications/Hive.app", home: "/Users/you"), "Installed app must not self-install")
        precondition(!HiveInstance.shouldSelfInstall(bundlePath: "/tmp/Hive-backup.app", home: "/Users/you"), "Temp bundle must not overwrite /Applications/Hive.app")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: []) == .launch)
        precondition(HiveInstance.resolveDuplicate(replace: true, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .replaceExisting)
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .focusExisting)
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.old/Contents/MacOS/HiveIDE"]) == .replaceExisting)
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.old/Contents/MacOS/HiveIDE", "/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .replaceExisting)
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/tmp/Hive-test.app", myExecutablePath: "/tmp/Hive-test.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .focusExisting)
        precondition(HiveInstance.shouldStartInBackground(arguments: ["HiveIDE", "--background"]) && HiveInstance.shouldStartInBackground(arguments: ["HiveIDE", "--replace"]) && !HiveInstance.shouldStartInBackground(arguments: ["HiveIDE"]))
        let lockFile = NSTemporaryDirectory() + "hive-lock-test-\(UUID().uuidString)/ide.lock"
        defer { try? FileManager.default.removeItem(atPath: (lockFile as NSString).deletingLastPathComponent) }
        let firstLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4242)
        precondition(firstLock.acquired && firstLock.fd >= 0 && (fcntl(firstLock.fd, F_GETFD) & FD_CLOEXEC) != 0, "Instance lock must acquire flock with FD_CLOEXEC")
        let secondLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4243)
        precondition(!secondLock.acquired && secondLock.holderPid == 4242, "Second concurrent instance must see flock held by PID 4242")
        if secondLock.fd >= 0 { Darwin.close(secondLock.fd) }
        Darwin.close(firstLock.fd)
        let thirdLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4244)
        precondition(thirdLock.acquired && HiveInstance.readPid(from: thirdLock.fd) == 4244, "Lock must be immediately acquirable after previous holder exits")
        if thirdLock.fd >= 0 { Darwin.close(thirdLock.fd) }

        // 4. AppDelegate desktop Spaces, MenuBar .accessory/.regular policy, fullscreen exit, Dock reopen
        let deskBeh = AppDelegate.desktopCollectionBehavior(from: [.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace])
        precondition(deskBeh.contains(.managed) && deskBeh.contains(.fullScreenPrimary) && !deskBeh.contains(.fullScreenAuxiliary) && !deskBeh.contains(.canJoinAllSpaces) && !deskBeh.contains(.moveToActiveSpace))
        precondition(AppDelegate.targetActivationPolicy(hasVisibleMainWindow: false) == .accessory && AppDelegate.targetActivationPolicy(hasVisibleMainWindow: true) == .regular)
        precondition(AppDelegate.needsFullScreenExitBeforeHide(styleMask: [.titled, .fullScreen]) && !AppDelegate.needsFullScreenExitBeforeHide(styleMask: [.titled]))
        precondition(AppDelegate.activationDelay(wasAccessory: true) > 0 && AppDelegate.activationDelay(wasAccessory: false) == 0)
        precondition(AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: []) && AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: false, miniaturized: false)]) && AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: true, miniaturized: true)]) && !AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: true, miniaturized: false)]))

        // 5. ApprovalsHUD, ApprovalItem, AppUpdateIndicator & MacControlIndicator
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "") == "1.889")
        precondition(AppUpdateIndicator.pendingVersion(running: "1.889", disk: "1.889", dismissed: "") == nil)
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "1.889") == nil)
        precondition(AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: false))
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: true, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: false))
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: true, voiceBusy: false, hasOpenWindow: false))
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: true))
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: true, hasOpenWindow: false))
        let apr1 = ApprovalItem(id: "apr-1", taskId: 1, tool: "mac_shell", action: "git_push", summary: "Run on Mac: Push Git commits to remote (origin main).", targetApp: "", targetUrl: "", status: "pending", taskTitle: "Truncated prompt", detail: "git push origin main", canAlwaysAllow: false)
        precondition(apr1.cleanSummary == "Push Git commits to remote (origin main)." && !apr1.canAlwaysAllow)
        let apr2 = ApprovalItem(id: "apr-2", taskId: 2, tool: "browser_click", action: "publish_action", summary: "Click \"Publish\" on creators.spotify.com", targetApp: "Safari", targetUrl: "https://creators.spotify.com/pod/show/x", status: "pending", taskTitle: "Podcast", detail: "https://creators.spotify.com/pod/show/x", canAlwaysAllow: false)
        precondition(apr2.cleanSummary == "Click \"Publish\" on creators.spotify.com")
        let directRestart = ApprovalItem(id: "a1", taskId: 1, tool: "mac_shell", action: "restart_hive", summary: "Restart Hive", targetApp: "", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: true)
        let directShell = ApprovalItem(id: "a2", taskId: 1, tool: "mac_shell", action: "destructive_shell", summary: "Delete folder", targetApp: "", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: false)
        let outboundApr = ApprovalItem(id: "a3", taskId: 1, tool: "publish_approval", action: "publish_action", summary: "Send email", targetApp: "Safari", targetUrl: "https://portal.example.edu", status: "pending", taskTitle: "", detail: "To: Dr. Smith\nBody: Hi")
        let pubAddon = ApprovalItem(id: "a4", taskId: 1, tool: "ui", action: "publish_addon", summary: "Publish Demo App", targetApp: "Hive Marketplace", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: false)
        precondition(directRestart.primaryActionLabel(hasEdits: false) == "Restart & Install Now" && directShell.primaryActionLabel(hasEdits: false) == "Run now")
        precondition(outboundApr.primaryActionLabel(hasEdits: false) == "Approve & send" && outboundApr.primaryActionLabel(hasEdits: true) == "Send edited")
        precondition(pubAddon.primaryActionLabel(hasEdits: false) == "Publish now" && !pubAddon.canAlwaysAllow)
        precondition(MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: [.control, .option]) && !MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: []) && !MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: [.command]))
        let revokeTmp = NSTemporaryDirectory() + "hive-revoke-test-\(UUID().uuidString)"
        defer { try? FileManager.default.removeItem(atPath: revokeTmp) }
        MacControlIndicator.writeRevokeMarker(at: revokeTmp, nowMs: 123456789)
        precondition((try? String(contentsOfFile: revokeTmp, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)) == "123456789")
        let tIdle = MacControlIndicator.transition(wasActive: false, deadline: nil, now: 1000)
        let tExpiredIdle = MacControlIndicator.transition(wasActive: false, deadline: 900, now: 1000)
        let tStart = MacControlIndicator.transition(wasActive: false, deadline: 1100, now: 1000)
        let tRelease = MacControlIndicator.transition(wasActive: true, deadline: nil, now: 1000)
        let tQuietRelease = MacControlIndicator.transition(wasActive: true, wasQuiet: true, deadline: nil, now: 1000)
        precondition(!tIdle.active && !tIdle.showToast && !tExpiredIdle.active && !tExpiredIdle.showToast && tStart.active && tStart.showToast && !tRelease.active && tRelease.showToast && !tQuietRelease.active && !tQuietRelease.showToast)
        let sigFull = MacControlIndicator.parseSignal("1900000000.5|full|Installer — Setup pkg"), sigApp = MacControlIndicator.parseSignal("1900000000.5|app|System Settings")
        precondition(sigFull.deadline == 1900000000.5 && !sigFull.quiet && sigFull.label == "Installer — Setup pkg" && sigApp.deadline == nil && sigApp.quiet)

        // 6. VoiceEngine silence detection, Esc handling, sessionGeneration drop, VoiceOverlayExemptPanel & WakeWord
        precondition(VoiceEngine.isCancelKey(keyCode: 53, flags: []) && !VoiceEngine.isCancelKey(keyCode: 53, flags: [.control, .option]) && !VoiceEngine.isCancelKey(keyCode: 36, flags: []))
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 1.0, transcribing: false, armed: false) == .cancel)
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 41.0, transcribing: false, armed: false) == .armConfirm)
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 41.0, transcribing: false, armed: true) == .cancel)
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false) == .cancel)
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 1.0, transcribing: false, armed: false, hasFloatingOverlay: true) == .dismissOverlay)
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false, hasFloatingOverlay: true) == .dismissOverlay)
        precondition(VoiceEngine.isSilentAudio(samples: [Int16](repeating: 0, count: 32_000)) && VoiceEngine.isSilentAudio(samples: [Int16](repeating: 140, count: 32_000)) && VoiceEngine.isSilentAudio(samples: [Int16](repeating: 6000, count: 4_000)))
        var clickOnly = [Int16](repeating: 60, count: 32_000); for i in 1000..<1250 { clickOnly[i] = 2400 }
        precondition(VoiceEngine.isSilentAudio(samples: clickOnly))
        var softSpeech = [Int16](repeating: 40, count: 16_000); for i in 2000..<6000 { softSpeech[i] = Int16(sin(Double(i) * 0.12) * 850.0) }
        precondition(!VoiceEngine.isSilentAudio(samples: softSpeech))
        let shortCaps = VoiceEngine.transcriptionTimeouts(durationSeconds: 3.0), longCaps = VoiceEngine.transcriptionTimeouts(durationSeconds: 90.0)
        precondition(shortCaps.noPartialSeconds == 6.0 && shortCaps.maxSeconds == 28.0 && longCaps.maxSeconds == 75.0)
        precondition(VoiceEngine.overallTranscriptionBudget(durationSeconds: 3.0) == 35.0 && VoiceEngine.perChunkTranscriptionBudget(durationSeconds: 35.0) <= 95.0 && VoiceEngine.overallTranscriptionBudget(durationSeconds: 240.0) >= 600.0)
        var fanNoise = [Int16](repeating: 0, count: 32_000); var lcg: UInt64 = 0x9E3779B97F4A7C15
        for i in 0..<fanNoise.count {
            lcg = lcg &* 6364136223846793005 &+ 1442695040888963407; let u1 = Double((lcg >> 32) & 0xFFFF) / 65535.0 - 0.5
            lcg = lcg &* 6364136223846793005 &+ 1442695040888963407; let u2 = Double((lcg >> 32) & 0xFFFF) / 65535.0 - 0.5
            fanNoise[i] = Int16((u1 + u2) * 1900.0)
        }
        precondition(VoiceEngine.isSilentAudio(samples: fanNoise))
        var speechOverNoise = fanNoise
        for i in 6_000..<14_000 { let env = 0.55 + 0.45 * sin(Double(i) * 0.0025); let v = Int32(speechOverNoise[i]) + Int32(sin(Double(i) * 0.14) * 3200.0 * env); speechOverNoise[i] = Int16(max(-32000, min(32000, v))) }
        precondition(!VoiceEngine.isSilentAudio(samples: speechOverNoise))
        func writeTestWav(_ samples: [Int16], to url: URL) {
            var b = Data("RIFF".utf8)
            var riff = UInt32(36 + samples.count * 2).littleEndian; b.append(Data(bytes: &riff, count: 4))
            b.append(Data("WAVEfmt ".utf8))
            var fmt = UInt32(16).littleEndian; b.append(Data(bytes: &fmt, count: 4))
            var pcm = UInt16(1).littleEndian, ch = UInt16(1).littleEndian; b.append(Data(bytes: &pcm, count: 2)); b.append(Data(bytes: &ch, count: 2))
            var sr = UInt32(16_000).littleEndian, br = UInt32(32_000).littleEndian; b.append(Data(bytes: &sr, count: 4)); b.append(Data(bytes: &br, count: 4))
            var ba = UInt16(2).littleEndian, bps = UInt16(16).littleEndian; b.append(Data(bytes: &ba, count: 2)); b.append(Data(bytes: &bps, count: 2))
            b.append(Data("data".utf8))
            var ds = UInt32(samples.count * 2).littleEndian; b.append(Data(bytes: &ds, count: 4))
            samples.withUnsafeBytes { b.append(contentsOf: $0) }
            try? b.write(to: url)
        }
        let silentWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-silent-\(UUID().uuidString).wav")
        let emptyWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-empty-\(UUID().uuidString).wav")
        let speechShortWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-speech-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: silentWav); try? FileManager.default.removeItem(at: emptyWav); try? FileManager.default.removeItem(at: speechShortWav) }
        writeTestWav([Int16](repeating: 0, count: 32_000), to: silentWav)
        writeTestWav([], to: emptyWav)
        var shortSpeechSamples = [Int16](repeating: 30, count: 8_000); for i in 1_000..<5_500 { shortSpeechSamples[i] = Int16(sin(Double(i) * 0.13) * 1600.0) }
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        precondition(VoiceEngine.isSilentAudio(wavURL: silentWav) && VoiceEngine.isSilentAudio(wavURL: emptyWav) && !VoiceEngine.hasSpeechEnergy(wavURL: silentWav))
        let ve = VoiceEngine(loadHistory: false)
        final class BackendCalls: @unchecked Sendable { let lock = NSLock(); var n = 0; func bump() { lock.withLock { n += 1 } }; var count: Int { lock.withLock { n } } }
        let backendCalls = BackendCalls()
        var silentDone = false, silentMs = 0.0, emptyMs = 0.0
        Task {
            let t0 = ProcessInfo.processInfo.systemUptime; await ve.transcribeFileForControl(silentWav, destination: .composer) { _, _ in backendCalls.bump(); return ("unexpected", false) }; silentMs = (ProcessInfo.processInfo.systemUptime - t0) * 1000.0
            let t1 = ProcessInfo.processInfo.systemUptime; await ve.transcribeFileForControl(emptyWav, destination: .quickBar) { _, _ in backendCalls.bump(); return ("unexpected", false) }; emptyMs = (ProcessInfo.processInfo.systemUptime - t1) * 1000.0
            silentDone = true
        }
        while !silentDone && Date() < Date().addingTimeInterval(0.5) { RunLoop.main.run(until: Date().addingTimeInterval(0.002)) }
        precondition(silentDone && backendCalls.count == 0 && ve.phase == .idle && ve.target == nil && silentMs < 250.0 && emptyMs < 250.0)
        var wsDone = false
        Task { await ve.transcribeFileForControl(speechShortWav, destination: .composer) { _, _ in ("   \n\t  ", false) }; wsDone = true }
        while !wsDone && Date() < Date().addingTimeInterval(0.5) { RunLoop.main.run(until: Date().addingTimeInterval(0.002)) }
        precondition(wsDone && ve.phase == .idle && ve.target == nil)
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        var stallFinished = false; let tStall0 = ProcessInfo.processInfo.systemUptime
        Task { await ve.transcribeFileForControl(speechShortWav, destination: .dictate, maxBudgetOverride: 0.08) { _, _ in try? await Task.sleep(for: .seconds(5.0)); return ("never", false) }; stallFinished = true }
        while !stallFinished && Date() < Date().addingTimeInterval(0.8) { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(stallFinished && (ProcessInfo.processInfo.systemUptime - tStall0) < 0.6 && ve.phase == .idle && ve.target == nil)
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        QuickBar.shared.text = ""; let genBefore = ve.sessionGeneration; var inflightExited = false
        Task { await ve.transcribeFileForControl(speechShortWav, destination: .quickBar) { _, _ in try? await Task.sleep(for: .seconds(2.5)); return ("stale late words", false) }; inflightExited = true }
        while ve.phase != .transcribing && Date() < Date().addingTimeInterval(2.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(ve.phase == .transcribing && ve.isTranscribing && ve.target == .quickBar)
        let genDuring = ve.sessionGeneration
        precondition(genDuring > genBefore && ve.handleEscape(eventTimestamp: 4242.0) && ve.phase == .idle && ve.target == nil && !ve.isActive && ve.sessionGeneration > genDuring)
        while !inflightExited && Date() < Date().addingTimeInterval(1.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(inflightExited && QuickBar.shared.text.isEmpty && ve.lastTranscript.isEmpty && !ve.applyTranscriptionResultIfCurrent("stale direct callback", destination: .quickBar, generation: genDuring, persistHistory: false))
        for (surf, ph) in [(VoiceEngine.Target.dictate, VoiceEngine.Phase.transcribing), (.composer, .starting), (.quickBar, .retry(speechShortWav, .quickBar)), (.dictate, .notice("Server voice not set up")), (.composer, .micDenied), (.dictate, .relaunchNeeded), (.dictate, .manual("saved")), (.dictate, .done("Pasted"))] {
            let g0 = ve.sessionGeneration; ve.setPhaseForControl(target: surf, phase: ph)
            precondition(ve.isActive && ve.handleEscape() && ve.phase == .idle && ve.target == nil && !ve.isActive && ve.sessionGeneration > g0)
        }
        let exemptChecks: [AnyObject] = [
            ApprovalHUDPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true),
            UpdateIndicatorPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true),
            MacControlPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true),
        ]
        precondition(exemptChecks.allSatisfy { $0 is VoiceOverlayExemptPanel })
        let pendingTimeout = DispatchWorkItem {}
        ve.setPhaseForControl(target: .composer, phase: .transcribing, pendingTimeout: pendingTimeout)
        var overlayDismissed = 0; let modalId = UUID()
        OverlayEscapeStack.shared.registerModal(id: modalId) { overlayDismissed += 1 }
        precondition(ve.handleEscape() && overlayDismissed == 1 && ve.phase == .transcribing && !pendingTimeout.isCancelled)
        precondition(ve.handleEscape() && ve.phase == .idle && pendingTimeout.isCancelled)
        ve.setPhaseForControl(target: .dictate, phase: .listening(Date()))
        var qbDismissed = 0
        precondition(OverlayEscapeStack.shared.dismissTopmostOverlay(quickBarVisible: true, quickBarWindow: nil, dismissQuickBar: { qbDismissed += 1 }, voiceTarget: ve.target) && qbDismissed == 1 && ve.isListening)
        ve.cancelAll(); precondition(ve.phase == .idle && ve.target == nil)
        let wakeOnly = MacWakeWordListener.parseWakeTranscript("Hey Hive"), wakeCmd = MacWakeWordListener.parseWakeTranscript("Hive, what time is it in Tokyo?")
        precondition(wakeOnly?.triggered == true && wakeOnly?.command == "" && wakeCmd?.triggered == true && wakeCmd?.command == "what time is it in Tokyo" && MacWakeWordListener.parseWakeTranscript("archive this beehive please") == nil)

        // 7. QuickBar (fn+Shift state machine, editor Enter/Shift+Enter/clipboard image guard, widget & stale-session guards)
        precondition(QuickBar.resolveFnShift(visible: false, quickBarListening: false, anyListening: false) == .openAndListen)
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: true, anyListening: true) == .finishAndSubmit)
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: true) == .stopDictation)
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: false) == .hide)
        let fakeShiftArrow = QuickBar.shouldTriggerFnShift(keyCode: 56, flags: [.function, .shift], fnKeyHeld: false)
        let realFnDown = QuickBar.shouldTriggerFnShift(keyCode: 63, flags: [.function], fnKeyHeld: false)
        let realFnShift = QuickBar.shouldTriggerFnShift(keyCode: 56, flags: [.function, .shift], fnKeyHeld: realFnDown.nextFnHeld)
        precondition(!fakeShiftArrow.chordActive && !fakeShiftArrow.nextFnHeld && realFnDown.nextFnHeld && !realFnDown.chordActive && realFnShift.chordActive && realFnShift.nextFnHeld)
        let qbBody = QuickBar.sessionPayload(prompt: "What should I eat?", frontApp: "Safari", provider: "codex", model: "", effort: "high", mode: "build")
        precondition(QuickBar.sessionEndpoint == "/api/sessions" && qbBody["prompt"] as? String == "What should I eat?" && qbBody["node"] as? String == "quickbar")
        precondition(!QuickBar.shouldShowWidget(sessionId: 1325, viewRev: 3, hasCustomView: false) && QuickBar.shouldShowWidget(sessionId: 1325, viewRev: 3, hasCustomView: true))
        let nowRef = Date()
        precondition(QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nil, now: nowRef) && QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nowRef.addingTimeInterval(-300), now: nowRef) && !QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nowRef.addingTimeInterval(-20), now: nowRef) && !QuickBar.shouldClearStaleReplyOnOpen(sending: true, unseenFinishedAt: nil, now: nowRef))
        let qbEditor = QuickBarTextView(); var qbSent = 0, qbLast = "", qbAllow = true
        qbEditor.submit = { text in guard qbAllow else { return false }; qbSent += 1; qbLast = text; return true }
        qbEditor.string = "first line"; qbEditor.setSelectedRange(NSRange(location: qbEditor.string.utf16.count, length: 0))
        func enterEvt(_ mods: NSEvent.ModifierFlags, keyCode: UInt16 = 36) -> NSEvent {
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: mods, timestamp: 0, windowNumber: 0, context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: keyCode)!
        }
        qbEditor.keyDown(with: enterEvt(.shift)); precondition(qbEditor.string == "first line\n" && qbSent == 0)
        qbAllow = false; qbEditor.keyDown(with: enterEvt([])); precondition(qbSent == 0 && qbEditor.string == "first line\n")
        qbAllow = true; qbEditor.keyDown(with: enterEvt([])); precondition(qbSent == 1 && qbLast == "first line\n" && qbEditor.string.isEmpty)
        qbEditor.string = "numpad send"; qbEditor.keyDown(with: enterEvt([], keyCode: 76)); precondition(qbSent == 2 && qbLast == "numpad send" && qbEditor.string.isEmpty)
        let pb = NSPasteboard.withUniqueName()
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let pngData = rep.representation(using: .png, properties: [:])!
        pb.clearContents(); pb.setData(pngData, forType: .png); precondition(QuickBarTextView.shouldAttachImage(from: pb))
        pb.clearContents(); pb.setData(pngData, forType: .tiff); pb.setString("Cell A1", forType: .string); pb.setString("{\\rtf1 Cell A1}", forType: .rtf)
        precondition(!QuickBarTextView.shouldAttachImage(from: pb), "Rich text/spreadsheet copy with TIFF preview must paste text")
        pb.releaseGlobally()

        // 8. AntigravityBridge (SQLite/pbtxt title resolution, USER_INPUT delivery guard, inbox-dirty, attachments)
        let agyHome = FileManager.default.temporaryDirectory.appendingPathComponent("hive-agy-bridge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: agyHome) }
        let agySid = "11111111-2222-3333-4444-555555555555", agySid2 = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
        try! FileManager.default.createDirectory(at: agyHome.appendingPathComponent(".gemini/antigravity/brain/\(agySid)"), withIntermediateDirectories: true)
        try! FileManager.default.createDirectory(at: agyHome.appendingPathComponent(".gemini/antigravity/annotations"), withIntermediateDirectories: true)
        try! "title: \"Review \\\"Live\\\" PRs\"\n".write(to: agyHome.appendingPathComponent(".gemini/antigravity/annotations/\(agySid).pbtxt"), atomically: true, encoding: .utf8)
        var sdb: OpaquePointer?
        precondition(sqlite3_open(agyHome.appendingPathComponent(".gemini/antigravity/conversation_summaries.db").path, &sdb) == SQLITE_OK)
        precondition(sqlite3_exec(sdb, "CREATE TABLE conversation_summaries(conversation_id TEXT, title TEXT, step_count INT, last_user_input_time TEXT, status TEXT); INSERT INTO conversation_summaries VALUES('\(agySid2)','Migrate Project To Cloudflare',12,'2026-12-25T05:00:00Z','CASCADE_RUN_STATUS_IDLE');", nil, nil, nil) == SQLITE_OK)
        sqlite3_close(sdb)
        precondition(AntigravityBridge.desktopSessionId(from: "antigravity:\(agySid)", home: agyHome.path) == agySid && AntigravityBridge.desktopSessionId(from: "antigravity:../bad", home: agyHome.path) == nil)
        precondition(AntigravityBridge.parseAnnotationTitle("title: \"Fix \\\"Chat\\\" Bug\" other: 1") == "Fix \"Chat\" Bug")
        let sqlRow = AntigravityBridge.summaryDbRow(for: agySid2, home: agyHome.path)
        precondition(sqlRow?.title == "Migrate Project To Cloudflare" && sqlRow?.stepCount == 12 && sqlRow?.status == "CASCADE_RUN_STATUS_IDLE")
        let cands = AntigravityBridge.candidateTitles(for: agySid2, fallbackTitles: ["Antigravity", "Hive", "Fallback Session"], home: agyHome.path, mapPath: agyHome.appendingPathComponent("missing.json").path)
        precondition(cands == ["Migrate Project To Cloudflare", "Fallback Session"])
        precondition(AntigravityBridge.titlesMatch(windowTitle: "Migrate Project To Cloudf...", expected: "Migrate Project To Cloudflare") && AntigravityBridge.titlesMatch(windowTitle: "hive — Review \"Live\" PRs", expected: "Review \"Live\" PRs") && !AntigravityBridge.titlesMatch(windowTitle: "Antigravity", expected: "Antigravity") && !AntigravityBridge.titlesMatch(windowTitle: "Other Chat", expected: "Migrate Project To Cloudflare"))
        let snap0 = AntigravityBridge.ActivitySnapshot(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING")
        precondition(!AntigravityBridge.didAdvance(from: snap0, to: snap0) && !AntigravityBridge.didAdvance(from: snap0, to: .init(transcriptSize: 420, stepCount: 8, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING")))
        precondition(AntigravityBridge.didAdvance(from: snap0, to: .init(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t2", status: "CASCADE_RUN_STATUS_RUNNING")))
        let txDir = agyHome.appendingPathComponent(".gemini/antigravity/brain/\(agySid)/.system_generated/logs")
        try! FileManager.default.createDirectory(at: txDir, withIntermediateDirectories: true)
        let txFile = txDir.appendingPathComponent("transcript.jsonl")
        let baseLine = "{\"type\":\"GENERIC\",\"content\":\"tool output\"}\n", toolLine = "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"thinking\"}\n", uiLine = "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\nsure this looks good\\n</USER_REQUEST>\"}\n"
        try! (baseLine + toolLine).write(to: txFile, atomically: true, encoding: .utf8)
        let bSz = UInt64(baseLine.utf8.count)
        precondition(!AntigravityBridge.didAdvance(from: .init(transcriptSize: bSz, stepCount: 1, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), to: .init(transcriptSize: UInt64((baseLine + toolLine).utf8.count), stepCount: 2, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), sid: agySid, sentText: "sure this looks good", home: agyHome.path))
        try! (baseLine + toolLine + uiLine).write(to: txFile, atomically: true, encoding: .utf8)
        precondition(AntigravityBridge.didAdvance(from: .init(transcriptSize: bSz, stepCount: 1, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), to: .init(transcriptSize: UInt64((baseLine + toolLine + uiLine).utf8.count), stepCount: 3, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), sid: agySid, sentText: "sure this looks good", home: agyHome.path))
        let dirtyPath = agyHome.appendingPathComponent("inbox-dirty.json").path
        AntigravityBridge.markInboxDirty(agentName: "antigravity:\(agySid)", path: dirtyPath, nowMs: 12345)
        let dirtyDict = (try? JSONDecoder().decode([String: Int64].self, from: Data(contentsOf: URL(fileURLWithPath: dirtyPath)))) ?? [:]
        let tmpImg = agyHome.appendingPathComponent("shot.png"); try! Data([0x89, 0x50, 0x4E, 0x47]).write(to: tmpImg)
        precondition(dirtyDict[agySid] == 12345 && AntigravityBridge.appendLocalAttachmentHints(text: "Hi", localFiles: [tmpImg]).contains("Local attachment on Mac: \(tmpImg.path)"))

        // 9. DurableOutboxStore atomic persistence + PendingAttachment + IdeStore.resolveAttachmentsForSend
        let outboxFile = agyHome.appendingPathComponent("mac-outbox.json")
        let outbox1 = DurableOutboxStore(fileURL: outboxFile)
        outbox1.enqueue(DurableOutboxEntry(clientMsgId: "cm-1", draftKey: "quickbar", taskId: nil, projectSlug: "hive", text: "Queued prompt", attachmentPaths: [], createdAt: 1000, attempts: 0))
        let outbox2 = DurableOutboxStore(fileURL: outboxFile)
        precondition(outbox2.hasPending && outbox2.loadPending().map(\.clientMsgId) == ["cm-1"])
        outbox2.markDelivered(clientMsgId: "cm-1")
        precondition(!outbox2.hasPending && DurableOutboxStore(fileURL: outboxFile).loadPending().isEmpty)
        let bigMov = agyHome.appendingPathComponent("Untitled.mov"), smallTxt = agyHome.appendingPathComponent("notes.txt"), missingMov = agyHome.appendingPathComponent("missing.mov"), lockedMov = agyHome.appendingPathComponent("locked.mov")
        try! Data(repeating: 0x42, count: 1024).write(to: bigMov); try! Data("ok".utf8).write(to: smallTxt); try! Data("x".utf8).write(to: lockedMov)
        try? FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: lockedMov.path); defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: lockedMov.path) }
        let attBig = PendingAttachment.from(url: bigMov, maxUploadBytes: 512), attSmall = PendingAttachment.from(url: smallTxt, maxUploadBytes: 512)
        precondition(attBig?.isLocalPathRef == true && attBig?.name == "Untitled.mov" && attSmall?.isLocalPathRef == false && PendingAttachment.from(url: missingMov, maxUploadBytes: 512) == nil && (geteuid() == 0 || PendingAttachment.from(url: lockedMov, maxUploadBytes: 512) == nil))
        let outboxPart = PendingAttachment.partitionForOutbox(text: "Trim", files: [bigMov, smallTxt], maxUploadBytes: 512)
        precondition(outboxPart.uploadPaths == [smallTxt.path] && outboxPart.text.contains(bigMov.standardizedFileURL.path))
        var sendDone = false, uploadedNames: [String] = [], okRes: IdeStore.AttachmentSendResolution? = nil, missRes: IdeStore.AttachmentSendResolution? = nil
        Task {
            okRes = await IdeStore.resolveAttachmentsForSend(draft: "Trim", files: [bigMov, smallTxt], maxUploadBytes: 512) { att, d in await MainActor.run { uploadedNames.append(att.name) }; return d.count == 2 ? "/api/files/notes.txt" : nil }
            missRes = await IdeStore.resolveAttachmentsForSend(draft: "Hi", files: [missingMov], maxUploadBytes: 512) { _, _ in "/api/files/bad" }
            await MainActor.run { sendDone = true }
        }
        while !sendDone && Date() < Date().addingTimeInterval(2.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(sendDone && uploadedNames == ["notes.txt"] && okRes == .resolved(parts: ["Trim", "[File: Untitled.mov (local Mac path: \(bigMov.standardizedFileURL.path), 1.0 KB)]", "Attachment: /api/files/notes.txt"]))
        if case let .failed(fn, msg) = missRes { precondition(fn == "missing.mov" && msg.contains("Couldn't attach")) } else { preconditionFailure("Missing file must fail cleanly") }

        // 10. IdeStore background state parsing, approvals context, dock badge, notifications, VM/local connection, deep links & updater helpers
        let stateJSON = Data(#"{"projects":[{"slug":"alpha","title":"Alpha","path":"/Users/you/alpha","status":"active","waiting_count":1,"subagent_owner_waiting_count":1}],"tasks":[{"id":100,"title":"Lead working","status":"working","project":"alpha","agent_id":10,"updated":5000,"subagent_owner_waiting_count":1,"waiting_subagent_ids":["3789"],"session_is_external":true,"execution_target":"mac"},{"id":101,"title":"Lead owner wait","status":"needs","project":"alpha","agent_id":10,"updated":4000,"needs_kind":"owner"},{"id":102,"title":"Parent paused","status":"needs","project":"alpha","agent_id":10,"updated":3000,"needs_kind":"parent"}],"approvals":[{"id":"apr-ctx-1","task_id":77,"agent_id":9,"tool":"shell","action":"git_push","summary":"Push Git commits","target_app":"Antigravity","target_url":"","status":"pending","task_title":"Release v2","detail":"git push origin main","project":"acme-web","folder":"/Users/you/acme-web","agent_name":"lead-mac","purpose":"Publish release tag"},{"id":"apr-ctx-2","task_id":78,"agent_id":10,"tool":"shell","action":"destructive_shell","summary":"Delete folder permanently","target_app":"Claude Code","target_url":"","status":"pending","task_title":"","detail":"rm -rf dist","project":"","folder":"/Users/you/mobile-kit","agent_name":"ios-worker","purpose":"Delete folder permanently"}],"nodes":[{"id":"iphone-1","name":"Owner iPhone","kind":"ios","seen":1000,"online":false},{"id":"mac-1","name":"Owner MacBook","kind":"mac","seen":1000,"engine":"antigravity","online":true},{"id":"legacy-1","name":"Legacy Node","kind":"linux","seen":50000}],"now":60000}"#.utf8)
        let parsed = IdeStore.parseDashboardState(data: stateJSON)!
        precondition(parsed.projects?.first?.slug == "alpha" && parsed.projects?.first?.subagentOwnerWaitingCount == 1)
        precondition(parsed.tasks?.count == 3 && parsed.tasks?[0].sessionIsExternal == true && parsed.tasks?[0].executionTarget == "mac" && parsed.tasks?[0].countsAsWaiting == true && parsed.tasks?[1].countsAsWaiting == true && parsed.tasks?[2].countsAsWaiting == false)
        precondition(parsed.approvals?.count == 2 && parsed.approvals?[0].contextProjectLabel == "acme-web" && parsed.approvals?[0].contextSubjectLabel == "Release v2" && parsed.approvals?[0].cleanPurpose == "Publish release tag")
        precondition(parsed.approvals?[1].contextProjectLabel == "mobile-kit" && parsed.approvals?[1].contextSubjectLabel == "ios-worker" && parsed.approvals?[1].cleanPurpose.isEmpty == true)
        precondition(parsed.nodes?.count == 3 && parsed.nodes?[0].isOnline(now: 1500) == false && parsed.nodes?[1].isOnline(now: 999_999) == true && parsed.nodes?[1].engine == "antigravity" && parsed.nodes?[2].isOnline(now: 60000) == true && parsed.nodes?[2].isOnline(now: 200_000) == false)
        precondition(IdeStore.totalOwnerWaitingBadgeCount(tasks: parsed.tasks!, approvalsCount: 1) == 3)
        var seenNotif = Set<String>(), seededNotif = false
        let seedBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: parsed.tasks!, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(seedBatch.isEmpty && seededNotif && seenNotif.contains("100:5000") && seenNotif.contains("101:4000"))
        var updatedTasks = parsed.tasks!; updatedTasks[0].updated = 9999
        let freshBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: updatedTasks, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(freshBatch.count == 1 && freshBatch[0].key == "100:9999" && freshBatch[0].subagentId == "3789")
        precondition(IdeStore.isVmConnected(nodeServer: "https://hive-edge.example.workers.dev", statusServer: "https://hive-edge.example.workers.dev", serverOnline: true, nodes: [], now: 1000))
        precondition(!IdeStore.isVmConnected(nodeServer: "http://127.0.0.1:8790", statusServer: "http://127.0.0.1:8790", serverOnline: true, nodes: [], now: 1000))
        precondition(!IdeStore.isVmConnected(nodeServer: "https://hive-edge.example.workers.dev", statusServer: "https://hive-edge.example.workers.dev", serverOnline: false, nodes: [], now: 1000))
        precondition(IdeStore.liveActivity(who: "thinking", text: "Checking Outlook rules", progress: "") == "Thinking: Checking Outlook rules")
        precondition(IdeStore.liveActivity(who: "tool-item", text: "{\"tool\":\"mac_input\",\"arguments\":{\"action\":\"click\"}}", progress: "") == "Running: mac_input(action=click)")
        precondition(IdeStore.liveActivity(who: "", text: "", progress: "Inspecting preferences") == "Inspecting preferences")
        precondition(IdeStore.stripTrailingEndTurn("Short answer.\n{\"done\":false,\"need\":\"Pick A\",\"outcome\":\"ok\",\"reply\":\"Short answer.\"}") == "Short answer.")
        precondition(IdeStore.parseHiveTaskTarget("hive://task/123")?.taskId == 123 && IdeStore.parseHiveTaskTarget("hive://tasks/456/?foo=1&log=9#top")?.logId == 9 && IdeStore.parseHiveTaskTarget("hive://task/0") == nil)
        precondition(IdeStore.serverFileURL(for: "/api/files/10185-Screenshot 05.51.png", base: "https://hive-edge.example.workers.dev/", token: "tok123")?.absoluteString == "https://hive-edge.example.workers.dev/api/files/10185-Screenshot%2005.51.png?key=tok123")
        precondition(IdeStore.jumpScript(app: "Safari", url: "https://www.example.com/page").contains("set current tab of w to t"))
        precondition(IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: false, newerSourceAvailable: false) == .upToDate && IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: true) == .available && IdeStore.macUpdatePhase(staleOnDisk: true, stagedPending: false, newerSourceAvailable: false) == .readyToRestart)
        precondition(!IdeStore.shouldOfferRunLocally(nodeServer: "https://hive-edge.example.workers.dev") && IdeStore.shouldOfferRunLocally(nodeServer: "http://127.0.0.1:8790") && IdeStore.savedVmBackupServer(nodeServer: "http://127.0.0.1:8790", backupServer: "https://hive-edge.example.workers.dev") == "https://hive-edge.example.workers.dev")
        precondition(IdeStore.settingsUpdateSubtitle(available: false, installing: false, needsRestart: false, detail: "Up to date").isEmpty && IdeStore.settingsUpdateSubtitle(available: true, installing: true, needsRestart: false, detail: "Up to date") == "Installing update…" && IdeStore.updateInstallProgressLabel(detail: "[phase 2/5] Compiling") == "Building local update…")
        let overlayStore = IdeStore(defaults: defaults, startPolling: false)
        overlayStore.requestOpenTaskOverlay(0); precondition(overlayStore.openTaskOverlaySeq == 0)
        overlayStore.requestOpenTaskOverlay(77); precondition(overlayStore.openTaskOverlaySeq == 1 && overlayStore.openTaskOverlayId == 77)
        overlayStore.openHiveTarget("hive://tasks/456?log=9"); precondition(overlayStore.notificationNavSeq == 1 && overlayStore.notificationNavTaskId == 456)

        let _ = Spinner(); let _ = Hair()
        print("PASS: all native Mac HiveIDE unit tests")
    }
}
SWIFT
sh automation/desktop/chat_static.test.sh
if [ "$(uname -s)" = "Darwin" ]; then
    swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/chat-tests"
    "$testdir/chat-tests"
else
    echo "PASS: static Mac HiveIDE guards (skipped Darwin-only swiftc harness on $(uname -s))"
fi
bash automation/desktop/web_bridge.test.sh
bash automation/desktop/media_audio.test.sh
bash automation/desktop/composer_undo.test.sh
bash automation/desktop/mac_fast_update.test.sh
