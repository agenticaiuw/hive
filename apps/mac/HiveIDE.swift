import AppKit
import Foundation
import SwiftUI
import UserNotifications

// MARK: - Window

struct ContentView: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        HiveWebShellView()
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.bg)
            .disabled(s.pendingTtsDownload != nil)
            .overlay {
                if let req = s.pendingTtsDownload {
                    ModalBackdrop(onDismiss: { s.pendingTtsDownload = nil }) {
                        VStack(alignment: .leading, spacing: 14) {
                            Text("Download natural Read Aloud voice?").font(Ink.subheadFont).foregroundStyle(Ink.text)
                            Text("Kokoro TTS (~\(req.sizeMb) MB, one-time) sounds much clearer than macOS system speech and runs privately on your Mac.")
                                .font(Ink.bodyFont).foregroundStyle(Ink.muted).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                            HStack(spacing: 10) {
                                Spacer()
                                Button("Use System Voice") { s.useSystemVoiceAndSpeak() }.buttonStyle(Pill())
                                Button("Download & Listen") { s.downloadTtsAndSpeak() }.buttonStyle(Pill(primary: true))
                            }
                        }
                        .padding(20).frame(width: 420).background(Ink.card)
                    }
                }
            }
            .foregroundStyle(Ink.text).font(Ink.bodyFont).tint(Ink.honey).preferredColorScheme(.dark).ignoresSafeArea()
    }
}

private final class MainWindowKeeper: NSObject, NSWindowDelegate {
    weak var appDelegate: AppDelegate?
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if appDelegate?.allowFullQuit == true { return true }
        appDelegate?.hideToMenuBar()
        return false
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    private var daemon: Process?
    private let windowKeeper = MainWindowKeeper()
    weak var keptMainWindow: NSWindow?
    var allowFullQuit = false
    var suppressInitialWindow = HiveInstance.shouldStartInBackground(arguments: CommandLine.arguments)
    var openMainWindowAction: (() -> Void)?
    private var pendingHideToMenuBar = false
    private var exitingFullScreenWindows: Set<ObjectIdentifier> = []

    private func mainWindows(excluding: NSWindow? = nil) -> [NSWindow] {
        var list = NSApp.windows.filter { $0 != excluding && !($0 is NSPanel) && $0.canBecomeMain }
        if let kept = keptMainWindow, kept != excluding, !list.contains(kept) { list.insert(kept, at: 0) }
        return list
    }
    func attachMainWindow(_ w: NSWindow) {
        keptMainWindow = w
        windowKeeper.appDelegate = self
        if w.delegate == nil || w.delegate === windowKeeper { w.delegate = windowKeeper }
        Self.configureDesktopWindow(w)
    }
    static func targetActivationPolicy(hasVisibleMainWindow: Bool) -> NSApplication.ActivationPolicy { hasVisibleMainWindow ? .regular : .accessory }
    static func needsFullScreenExitBeforeHide(styleMask: NSWindow.StyleMask) -> Bool { styleMask.contains(.fullScreen) }
    static func activationDelay(wasAccessory: Bool) -> TimeInterval { wasAccessory ? 0.08 : 0.0 }
    private func finishHideToMenuBar() {
        guard pendingHideToMenuBar, !allowFullQuit else { return }
        pendingHideToMenuBar = false
        exitingFullScreenWindows.removeAll()
        for w in mainWindows() { w.orderOut(nil) }
        if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
    }
    func hideToMenuBar() {
        guard !allowFullQuit else { return }
        pendingHideToMenuBar = true
        let wins = mainWindows()
        var waitingFullScreen: [NSWindow] = []
        for w in wins {
            if Self.needsFullScreenExitBeforeHide(styleMask: w.styleMask) {
                exitingFullScreenWindows.insert(ObjectIdentifier(w))
                waitingFullScreen.append(w)
            } else {
                w.orderOut(nil)
            }
        }
        if waitingFullScreen.isEmpty {
            finishHideToMenuBar()
            return
        }
        // Exit macOS native fullscreen BEFORE ordering out so Mission Control never keeps a stuck black Fullscreen Space.
        for w in waitingFullScreen { w.toggleFullScreen(nil) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in
            guard let self, self.pendingHideToMenuBar else { return }
            self.finishHideToMenuBar()
        }
    }
    static func desktopCollectionBehavior(from current: NSWindow.CollectionBehavior) -> NSWindow.CollectionBehavior {
        current.subtracting([.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace, .stationary, .transient]).union([.managed, .fullScreenPrimary])
    }
    static func configureDesktopWindow(_ w: NSWindow) {
        w.collectionBehavior = desktopCollectionBehavior(from: w.collectionBehavior)
        w.level = .normal
        w.titlebarAppearsTransparent = true
        w.titleVisibility = .hidden
        w.backgroundColor = NSColor(srgbRed: 14.0 / 255.0, green: 15.0 / 255.0, blue: 18.0 / 255.0, alpha: 1)
    }
    static func shouldReopenMainWindow(hasVisibleWindowsFlag: Bool, mainWindows: [(visible: Bool, miniaturized: Bool)]) -> Bool {
        !hasVisibleWindowsFlag || !mainWindows.contains(where: { $0.visible && !$0.miniaturized })
    }
    func showDesktopWindow() {
        suppressInitialWindow = false
        pendingHideToMenuBar = false
        exitingFullScreenWindows.removeAll()
        let wasAccessory = NSApp.activationPolicy() != .regular || NSRunningApplication.current.activationPolicy != .regular
        if NSApp.activationPolicy() != .regular { NSApp.setActivationPolicy(.regular) }
        let activate = { NSRunningApplication.current.activate(options: [.activateAllWindows]); NSApp.activate() }
        let present = { [weak self] in
            guard let self, !self.pendingHideToMenuBar else { return }
            activate()
            let wins = self.mainWindows()
            if let existing = wins.first {
                for extra in wins.dropFirst() { extra.orderOut(nil) }
                self.attachMainWindow(existing)
                existing.alphaValue = 1
                if existing.isMiniaturized { existing.deminiaturize(nil) }
                existing.makeKeyAndOrderFront(nil)
                activate()
            } else {
                self.openMainWindowAction?()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
                    guard let self, !self.pendingHideToMenuBar else { return }
                    let opened = self.mainWindows()
                    if let first = opened.first {
                        self.attachMainWindow(first); first.alphaValue = 1
                        if first.isMiniaturized { first.deminiaturize(nil) }
                        first.makeKeyAndOrderFront(nil); activate()
                    } else {
                        self.openMainWindowAction?()
                    }
                }
            }
        }
        guard wasAccessory else { DispatchQueue.main.async(execute: present); return }
        // Wait until WindowServer finishes promoting .accessory -> .regular so macOS switches to a normal Desktop Space instead of floating over another app's fullscreen Space.
        func waitRegular(_ left: Int) {
            guard !pendingHideToMenuBar else { return }
            if NSRunningApplication.current.activationPolicy == .regular || left <= 0 {
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.activationDelay(wasAccessory: true), execute: present)
            } else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { waitRegular(left - 1) }
            }
        }
        DispatchQueue.main.async { waitRegular(20) }
    }
    func quitCompletely() { allowFullQuit = true; NSApp.terminate(nil) }
    func applicationWillFinishLaunching(_ notification: Notification) { NSApp.setActivationPolicy(Self.targetActivationPolicy(hasVisibleMainWindow: !suppressInitialWindow)) }
    static weak var shared: AppDelegate?
    static func quitCompletely() {
        shared?.allowFullQuit = true
        NSApp.terminate(nil)
    }
    func applicationDidFinishLaunching(_ notification: Notification) {
        Self.shared = self
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "") + "/hive"
        if FileManager.default.isExecutableFile(atPath: bin) {
            let p = Process(); p.executableURL = URL(fileURLWithPath: bin); p.arguments = ["daemon"]
            p.environment = ProcessInfo.processInfo.environment.merging(["HIVE_APP_PID": "\(ProcessInfo.processInfo.processIdentifier)"]) { _, new in new }
            try? p.run(); daemon = p
        }
        if suppressInitialWindow {
            hideToMenuBar()
            DispatchQueue.main.async { [weak self] in if self?.suppressInitialWindow == true { self?.hideToMenuBar() } }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willPowerOffNotification, object: nil, queue: .main) { [weak self] _ in self?.allowFullQuit = true }
        NotificationCenter.default.addObserver(forName: NSWindow.didExitFullScreenNotification, object: nil, queue: .main) { [weak self] note in
            guard let self, let w = note.object as? NSWindow else { return }
            let oid = ObjectIdentifier(w)
            guard self.exitingFullScreenWindows.remove(oid) != nil else { return }
            if self.pendingHideToMenuBar {
                w.orderOut(nil)
                if self.exitingFullScreenWindows.isEmpty { self.finishHideToMenuBar() }
            }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { [weak self] note in
            guard let self, let closing = note.object as? NSWindow, !(closing is NSPanel), closing.canBecomeMain else { return }
            if self.keptMainWindow === closing { self.keptMainWindow = nil }
            self.exitingFullScreenWindows.remove(ObjectIdentifier(closing))
            DispatchQueue.main.async {
                guard !self.allowFullQuit, !self.mainWindows(excluding: closing).contains(where: { $0.isVisible }) else { return }
                if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
            }
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("app.hive.mac.quitForReplace"), object: nil, queue: .main) { [weak self] note in
            if note.object as? String != "\(ProcessInfo.processInfo.processIdentifier)" { self?.quitCompletely() }
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("app.hive.mac.showWindow"), object: nil, queue: .main) { [weak self] _ in self?.showDesktopWindow() }
        Task { @MainActor in
            HiveInstance.registerSafariExtension(); IdeStore.shared.refreshTtsStatus()
            MacControlIndicator.shared.start(); AppUpdateIndicator.shared.start(); QuickBar.shared.start(); VoiceEngine.shared.recoverPendingOnLaunch(); MacWakeWordListener.shared.startIfEnabled()
        }
        if Bundle.main.bundleIdentifier != nil {
            let center = UNUserNotificationCenter.current()
            center.delegate = self
            center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
        }
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
            if ev.keyCode == 53 && ev.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty {
                if IdeStore.shared.ttsSpeaking && !VoiceEngine.shared.isActive {
                    IdeStore.shared.stopReadAloud()
                    return nil
                }
            }
            return ev
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply { if allowFullQuit { return .terminateNow }; hideToMenuBar(); return .terminateCancel }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        let states = mainWindows().map { (visible: $0.isVisible, miniaturized: $0.isMiniaturized) }
        if Self.shouldReopenMainWindow(hasVisibleWindowsFlag: flag, mainWindows: states) { showDesktopWindow() }
        return true
    }
    nonisolated static func deepLinkPayload(for url: URL) -> [String: Any]? {
        guard url.scheme?.lowercased() == "hive" else { return nil }
        let host = (url.host ?? "").lowercased(), segs = url.pathComponents.filter { $0 != "/" }
        var payload: [String: Any] = ["url": url.absoluteString]
        if (host == "task" || host == "tasks" || host == "task-view"), let tid = segs.first.flatMap(Int.init), tid > 0 {
            payload["taskId"] = tid
            let lid = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name.lowercased() == "log" }?.value.flatMap(Int.init) ?? 0
            if lid > 0 { payload["logId"] = lid }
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
    func application(_ application: NSApplication, open urls: [URL]) {
        guard let url = urls.first(where: { $0.scheme?.lowercased() == "hive" }) else { return }
        showDesktopWindow()
        Task { @MainActor in
            guard let payload = Self.deepLinkPayload(for: url) else { return }
            HiveWebBridge.shared.pushEvent("nav:open", payload: payload)
        }
    }
    func applicationWillTerminate(_ notification: Notification) { IdeStore.shared.flushAllDraftsSynchronously(); IdeStore.shared.applyStagedUpdateOnQuitIfPending(); VoiceEngine.shared.shutdown() }
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler completionHandler: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo
        let tid = (info["task_id"] as? NSNumber)?.intValue ?? (info["task_id"] as? Int) ?? 0
        let subId = (info["subagent_id"] as? String) ?? ""
        showDesktopWindow()
        Task { @MainActor in
            IdeStore.shared.openFromNotification(taskId: tid, subagentId: subId)
        }
        completionHandler()
    }
}

@main
enum HiveEntry {
    static func main() {
        if CommandLine.arguments.count >= 3 && CommandLine.arguments[1] == "apple" { runAppleEventKit(CommandLine.arguments[2]); exit(0) }
        if HiveInstance.installToApplicationsIfNeeded() { exit(0) }
        HiveInstance.enforceSingleInstance()
        if let fontsDir = Bundle.main.resourceURL?.appendingPathComponent("Fonts"),
           let urls = try? FileManager.default.contentsOfDirectory(at: fontsDir, includingPropertiesForKeys: nil) {
            for u in urls where u.pathExtension.lowercased() == "ttf" || u.pathExtension.lowercased() == "otf" {
                CTFontManagerRegisterFontsForURL(u as CFURL, .process, nil)
            }
        }
        if let urls = Bundle.main.urls(forResourcesWithExtension: "ttf", subdirectory: nil) {
            for u in urls { CTFontManagerRegisterFontsForURL(u as CFURL, .process, nil) }
        }
        HiveIDEApp.main()
    }
}

private struct QuietWindowSuppressor: NSViewRepresentable {
    let delegate: AppDelegate
    final class Probe: NSView {
        weak var delegate: AppDelegate?
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            super.viewWillMove(toWindow: newWindow)
            guard let w = newWindow else { return }
            delegate?.attachMainWindow(w)
            guard let d = delegate, d.suppressInitialWindow else { return }
            w.alphaValue = 0
            DispatchQueue.main.async {
                guard d.suppressInitialWindow else { w.alphaValue = 1; return }
                w.orderOut(nil)
                w.alphaValue = 1
            }
        }
    }
    func makeNSView(context: Context) -> Probe { let v = Probe(); v.delegate = delegate; return v }
    func updateNSView(_ v: Probe, context: Context) { v.delegate = delegate }
}

struct HiveIDEApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @Environment(\.openWindow) private var openWindow
    // Hive's own icon in the menu bar, at menu-bar size.
    static let menuIcon: NSImage = {
        let icon = NSApp.applicationIconImage ?? NSImage()
        return NSImage(size: NSSize(width: 18, height: 18), flipped: false) { rect in
            NSBezierPath(roundedRect: rect, xRadius: 4.5, yRadius: 4.5).addClip(); icon.draw(in: rect); return true
        }
    }()
    var body: some Scene {
        Window("Hive", id: "main") {
            ContentView(s: IdeStore.shared)
                .frame(minWidth: 900, minHeight: 600)
                .background(QuietWindowSuppressor(delegate: delegate))
                .onAppear {
                    delegate.openMainWindowAction = { openWindow(id: "main") }
                    if delegate.suppressInitialWindow {
                        delegate.hideToMenuBar()
                    }
                }
        }
            .defaultSize(width: 1240, height: 800).windowStyle(.hiddenTitleBar)
            .commands {
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "settings"]) }.keyboardShortcut(",", modifiers: .command)
                }
                CommandGroup(replacing: .appTermination) {
                    Button("Close to Menu Bar") { delegate.hideToMenuBar() }.keyboardShortcut("q")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Session") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "home", "focusComposer": true]) }.keyboardShortcut("n")
                }
                CommandGroup(after: .toolbar) {
                    Button("Hive") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "home"]) }.keyboardShortcut("1")
                    Button("Knowledge Base") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "knowledge"]) }.keyboardShortcut("2")
                    Button("Add-ons") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "addons"]) }.keyboardShortcut("3")
                    Button("Settings") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "settings"]) }.keyboardShortcut("4")
                    Button("Terminal") { delegate.showDesktopWindow(); HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "terminal"]) }.keyboardShortcut("j")
                    Divider()
                    Button("Toggle Right Panel") { HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "toggleRightPanel"]) }
                        .keyboardShortcut("b", modifiers: [.command, .option])
                }
            }
        MenuBarExtra {
            Button("Dictate Everywhere (fn)") { VoiceEngine.shared.toggle(.dictate) }
            if !VoiceEngine.shared.lastTranscript.isEmpty {
                Button("Copy Last Dictation") { VoiceEngine.shared.copyManually(VoiceEngine.shared.lastTranscript) }
            }
            Button("Quick Bar (fn+Shift)") { QuickBar.shared.toggle() }
            Button("Open Hive") {
                delegate.openMainWindowAction = { openWindow(id: "main") }
                delegate.showDesktopWindow()
                HiveWebBridge.shared.pushEvent("nav:open", payload: ["route": "home"])
            }
            Divider()
            Button("Quit Hive Completely") { delegate.quitCompletely() }
        } label: {
            Image(nsImage: Self.menuIcon)
                .onAppear { delegate.openMainWindowAction = { openWindow(id: "main") } }
        }
    }
}
