import AppKit
import Foundation
import SwiftUI

// Nonactivating floating bar showing live work/thinking dialogue and a Take Back button + ⌃⌥⎋ hotkey.
@MainActor
final class MacControlIndicator {
    static let shared = MacControlIndicator()
    nonisolated static let revokePath = NSHomeDirectory() + "/.hive/control-revoke"
    nonisolated static let activePath = NSHomeDirectory() + "/.hive/control-active"
    private var observer: NSObjectProtocol?
    private var panel: NSPanel?
    private var expiry: Timer?
    private var dismissal: Timer?
    private var dialogueTimer: Timer?
    private var syncTimer: Timer?
    private var globalKeyMon: Any?
    private var localKeyMon: Any?
    private var isActive = false
    private var isQuiet = false
    private var activeLabel = ""
    private var currentDeadline: TimeInterval = 0
    private var lastStatusText = "You can use your Mac again"

    nonisolated static func isTakeBackShortcut(keyCode: UInt16, flags: NSEvent.ModifierFlags) -> Bool {
        keyCode == 53 && flags.intersection([.control, .option, .command, .shift]) == [.control, .option]
    }

    nonisolated static func writeRevokeMarker(at path: String = revokePath, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? "\(nowMs)\n".write(to: url, atomically: true, encoding: .utf8)
    }

    nonisolated static func parseSignal(_ raw: String?) -> (deadline: TimeInterval?, quiet: Bool, label: String) {
        let s = (raw ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return (nil, false, "") }
        let parts = s.split(separator: "|", maxSplits: 2)
        let mode = parts.count > 1 ? String(parts[1]) : ""
        let label = parts.count > 2 ? String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines) : ""
        let quiet = mode == "quiet" || mode == "app"
        return (quiet ? nil : TimeInterval(parts[0]), quiet, label)
    }

    nonisolated static func transition(wasActive: Bool, wasQuiet: Bool = false, deadline: TimeInterval?, now: TimeInterval) -> (active: Bool, showToast: Bool) {
        let active = deadline.map { $0 > now } ?? false
        return (active, active || (wasActive && !wasQuiet))
    }

    func start() {
        observer = DistributedNotificationCenter.default().addObserver(
            forName: Notification.Name("app.hive.mac.control"), object: nil, queue: .main
        ) { notification in
            let sig = Self.parseSignal(notification.object as? String)
            Task { @MainActor in self.update(sig.deadline, quiet: sig.quiet, label: sig.label) }
        }
        syncFromDisk()
        syncTimer?.invalidate()
        syncTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { _ in
            Task { @MainActor in MacControlIndicator.shared.syncFromDisk() }
        }
    }

    private func syncFromDisk() {
        let sig = Self.parseSignal(try? String(contentsOfFile: Self.activePath, encoding: .utf8))
        let now = Date().timeIntervalSince1970
        if let d = sig.deadline, d > now {
            if !isActive || abs(d - currentDeadline) > 1.5 || isQuiet != sig.quiet || activeLabel != sig.label { update(d, quiet: sig.quiet, label: sig.label) }
            else { panel?.orderFrontRegardless() }
        } else if isActive { update(nil, quiet: isQuiet) }
    }

    func refreshDialogue() {
        guard isActive else { return }
        render(active: true, statusText: lastStatusText)
    }

    func takeBackControl() {
        Self.writeRevokeMarker()
        try? FileManager.default.removeItem(atPath: Self.activePath)
        guard isActive else { panel?.orderOut(nil); return }
        isQuiet = false
        lastStatusText = "You took back control"
        update(nil, quiet: false, statusText: "You took back control")
    }

    private func stopMonitors() {
        dialogueTimer?.invalidate(); dialogueTimer = nil
        if let m = globalKeyMon { NSEvent.removeMonitor(m); globalKeyMon = nil }
        if let m = localKeyMon { NSEvent.removeMonitor(m); localKeyMon = nil }
    }

    private func startMonitors() {
        stopMonitors()
        globalKeyMon = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
            }
        }
        localKeyMon = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
            if Self.isTakeBackShortcut(keyCode: e.keyCode, flags: e.modifierFlags) {
                Task { @MainActor in self?.takeBackControl() }
                return nil
            }
            return e
        }
        dialogueTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { _ in
            Task { @MainActor in
                IdeStore.shared.refreshState()
                MacControlIndicator.shared.refreshDialogue()
            }
        }
    }

    private func render(active: Bool, statusText: String) {
        let width: CGFloat = active ? 460 : 360
        let height: CGFloat = active ? 82 : 54
        let window = panel ?? MacControlPanel(contentRect: NSRect(x: 0, y: 0, width: width, height: height),
                                      styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel = window
        window.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.statusWindow)) + 1)
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        window.hidesOnDeactivate = false; window.canHide = false
        window.isOpaque = false; window.backgroundColor = .clear
        window.hasShadow = true; window.ignoresMouseEvents = !active
        window.setContentSize(NSSize(width: width, height: height))
        if active {
            let line = activeLabel.isEmpty ? "Controlling Mac…" : activeLabel
            window.contentView = NSHostingView(rootView:
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 10) {
                        Image(systemName: "cursorarrow").foregroundStyle(Ink.honey)
                        Text("Hive is using mouse & keyboard")
                            .font(Ink.bodyFont(.semibold)).foregroundStyle(Color.white).lineLimit(1)
                        Spacer(minLength: 6)
                        Button { [weak self] in
                            self?.takeBackControl()
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "hand.raised.fill").font(.system(size: 11, weight: .semibold))
                                Text("Take back").font(Ink.metaFont(.semibold))
                                Text("⌃⌥⎋").font(mono(10.5))
                                    .padding(.horizontal, 4.5).padding(.vertical, 1)
                                    .background(Color.black.opacity(0.24), in: RoundedRectangle(cornerRadius: 4))
                            }
                            .foregroundStyle(Color.white)
                            .padding(.horizontal, 10).padding(.vertical, 5)
                            .background(Color.red.opacity(0.88), in: Capsule())
                        }.buttonStyle(HandPlain())
                    }
                    Text(line)
                        .font(Ink.metaFont)
                        .foregroundStyle(Color.white.opacity(0.85))
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .frame(width: width, height: height)
                .background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        } else {
            window.contentView = NSHostingView(rootView:
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill")
                    Text(statusText).font(Ink.bodyFont(.semibold))
                }.foregroundStyle(Color.green)
                    .frame(width: width, height: height).background(.ultraThickMaterial, in: RoundedRectangle(cornerRadius: 14))
            )
        }
        if let screen = NSScreen.screens.first(where: { $0.frame.contains(NSEvent.mouseLocation) }) ?? NSScreen.main ?? NSScreen.screens.first {
            let frame = screen.visibleFrame
            window.setFrameOrigin(NSPoint(x: frame.midX - width / 2, y: frame.maxY - height - 16))
        }
        window.orderFrontRegardless()
    }

    private func update(_ deadline: TimeInterval?, quiet: Bool = false, label: String = "", statusText: String = "You can use your Mac again") {
        expiry?.invalidate(); dismissal?.invalidate()
        let t = Self.transition(wasActive: isActive, wasQuiet: isQuiet, deadline: deadline, now: Date().timeIntervalSince1970)
        isActive = t.active
        if t.active {
            isQuiet = quiet; activeLabel = label; currentDeadline = deadline ?? 0
            lastStatusText = "You can use your Mac again"
            startMonitors()
        } else {
            isQuiet = false; activeLabel = ""; currentDeadline = 0
            stopMonitors()
            guard t.showToast else { panel?.orderOut(nil); return }
        }
        render(active: t.active, statusText: statusText)
        if let deadline, t.active {
            expiry = Timer.scheduledTimer(withTimeInterval: max(0.1, deadline - Date().timeIntervalSince1970), repeats: false) { _ in
                Task { @MainActor in self.update(nil, quiet: self.isQuiet) }
            }
        } else {
            dismissal = Timer.scheduledTimer(withTimeInterval: 4, repeats: false) { _ in
                Task { @MainActor in self.panel?.orderOut(nil) }
            }
        }
    }
}
