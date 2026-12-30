import AppKit
import ApplicationServices
import Foundation

/// Runs the global `fn`/`fn+Shift`/`Esc` CGEventTap on a dedicated `.userInteractive` thread so normal keyboard
/// typing system-wide passes through in <1µs without ever blocking on Hive's SwiftUI/AppKit main runloop.
final class QuickBarEventTapRunner: @unchecked Sendable {
    private final class TapContext {
        let runner: QuickBarEventTapRunner
        let onFnTap: @Sendable () -> Void
        let onFnShift: @Sendable () -> Void
        let onEscape: @Sendable (TimeInterval) -> Bool
        init(runner: QuickBarEventTapRunner, onFnTap: @escaping @Sendable () -> Void, onFnShift: @escaping @Sendable () -> Void, onEscape: @escaping @Sendable (TimeInterval) -> Bool) {
            self.runner = runner; self.onFnTap = onFnTap; self.onFnShift = onFnShift; self.onEscape = onEscape
        }
    }
    private let lock = NSLock()
    private var _tap: CFMachPort?
    private var _attached = false
    private var fnDown: TimeInterval = 0
    private var fnKeyHeld = false
    private var fnShiftChord = false
    var isAttached: Bool { lock.lock(); let ok = _attached; lock.unlock(); return ok }
    var isEnabled: Bool { lock.lock(); let t = _tap; lock.unlock(); return t.map { CGEvent.tapIsEnabled(tap: $0) } ?? false }
    func start(onFnTap: @escaping @Sendable () -> Void, onFnShift: @escaping @Sendable () -> Void, onEscape: @escaping @Sendable (TimeInterval) -> Bool) -> Bool {
        let sem = DispatchSemaphore(value: 0)
        final class Flag: @unchecked Sendable { var ok = false }
        let res = Flag()
        let thread = Thread { [self] in
            let mask: CGEventMask = (1 << CGEventType.flagsChanged.rawValue) | (1 << CGEventType.keyDown.rawValue)
            let box = TapContext(runner: self, onFnTap: onFnTap, onFnShift: onFnShift, onEscape: onEscape)
            let userInfo = Unmanaged.passRetained(box).toOpaque()
            guard let tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask, callback: { _, type, event, info in
                guard let info else { return Unmanaged.passUnretained(event) }
                let ctx = Unmanaged<TapContext>.fromOpaque(info).takeUnretainedValue()
                if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                    ctx.runner.lock.lock(); let t = ctx.runner._tap; ctx.runner.lock.unlock()
                    if let t { CGEvent.tapEnable(tap: t, enable: true) }
                    return Unmanaged.passUnretained(event)
                }
                guard type == .flagsChanged || type == .keyDown else { return Unmanaged.passUnretained(event) }
                let keyCode = UInt16(event.getIntegerValueField(.keyboardEventKeycode))
                if type == .keyDown && keyCode != 53 {
                    ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                    return Unmanaged.passUnretained(event)
                }
                let flags = NSEvent.ModifierFlags(rawValue: UInt(event.flags.rawValue))
                if type == .flagsChanged {
                    let fn = keyCode == 63 || keyCode == 179, shift = keyCode == 56 || keyCode == 60
                    if (fn || shift) && flags.intersection([.command, .option, .control]).isEmpty {
                        let st = QuickBar.shouldTriggerFnShift(keyCode: keyCode, flags: flags, fnKeyHeld: ctx.runner.fnKeyHeld)
                        ctx.runner.fnKeyHeld = st.nextFnHeld
                        if st.chordActive { ctx.runner.fnShiftChord = true; ctx.runner.fnDown = 0 }
                        else if ctx.runner.fnShiftChord { ctx.runner.fnShiftChord = false; ctx.onFnShift() }
                        else if fn && flags.contains(.function) { ctx.runner.fnDown = ProcessInfo.processInfo.systemUptime }
                        else {
                            if fn, ctx.runner.fnDown > 0, (ProcessInfo.processInfo.systemUptime - ctx.runner.fnDown) < 1.2 {
                                ctx.runner.fnDown = 0; ctx.onFnTap(); return nil
                            }
                            ctx.runner.fnDown = 0
                        }
                        return Unmanaged.passUnretained(event)
                    }
                    if !flags.contains(.function) { ctx.runner.fnKeyHeld = false }
                    ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                    return Unmanaged.passUnretained(event)
                }
                ctx.runner.fnDown = 0; ctx.runner.fnShiftChord = false
                if flags.intersection([.command, .option, .control]).isEmpty, ctx.onEscape(Double(event.timestamp) / 1e9) { return nil }
                return Unmanaged.passUnretained(event)
            }, userInfo: userInfo) else {
                Unmanaged<TapContext>.fromOpaque(userInfo).release()
                sem.signal(); return
            }
            self.lock.lock(); self._tap = tap; self._attached = true; self.lock.unlock()
            let source = CFMachPortCreateRunLoopSource(nil, tap, 0)
            CFRunLoopAddSource(CFRunLoopGetCurrent(), source, .commonModes)
            CGEvent.tapEnable(tap: tap, enable: true)
            res.ok = true; sem.signal()
            CFRunLoopRun()
        }
        thread.name = "app.hive.mac.eventtap"
        thread.qualityOfService = .userInteractive
        thread.start()
        _ = sem.wait(timeout: .now() + 1.0)
        return res.ok
    }
}

extension QuickBar {
    func start() {
        guard localMon == nil else { return }
        purgeLegacySavedReply()
        let mask: NSEvent.EventTypeMask = [.flagsChanged, .keyDown]
        localMon = NSEvent.addLocalMonitorForEvents(matching: mask) { [weak self] e in
            let (t, k, m, ts) = (e.type, e.keyCode, e.modifierFlags, e.timestamp)
            if t == .keyDown && k != 53 {
                if let self, !self.tapRunner.isAttached {
                    MainActor.assumeIsolated { self.fnDown = nil; self.fnShiftChord = false }
                }
                return e
            }
            let swallow = MainActor.assumeIsolated {
                guard let self else { return false }
                if t == .flagsChanged, self.tapRunner.isAttached { return false }
                return self.handle(type: t, keyCode: k, flags: m, local: true, timestamp: ts)
            }
            return swallow ? nil : e
        }
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        if AXIsProcessTrustedWithOptions(opts) { attachGlobal() } else {
            axTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] t in
                guard AXIsProcessTrusted() else { return }; t.invalidate()
                guard let me = self else { return }; Task { @MainActor in me.attachGlobal() }
            }
        }
    }

    private func attachGlobal() {
        guard !tapRunner.isEnabled, globalMon == nil else { return }
        let started = tapRunner.start(
            onFnTap: { DispatchQueue.main.async { VoiceEngine.shared.toggle(.dictate) } },
            onFnShift: { DispatchQueue.main.async { QuickBar.shared.toggle() } },
            onEscape: { ts in
                final class SwallowBox: @unchecked Sendable { var value = false }
                let box = SwallowBox(), sem = DispatchSemaphore(value: 0)
                DispatchQueue.main.async { box.value = QuickBar.shared.handleEscapeOnly(local: false, timestamp: ts); sem.signal() }
                if sem.wait(timeout: .now() + 0.08) == .timedOut, VoiceEngine.isImmediateEscapeCancelActive {
                    VoiceEngine.abortInFlightFromEventTap(); return true
                }
                return box.value
            }
        )
        if started { return }
        globalMon = NSEvent.addGlobalMonitorForEvents(matching: [.flagsChanged, .keyDown]) { [weak self] e in
            let (t, k, m, ts) = (e.type, e.keyCode, e.modifierFlags, e.timestamp)
            guard t == .flagsChanged || k == 53 else { return }
            guard let me = self else { return }
            Task { @MainActor in _ = me.handle(type: t, keyCode: k, flags: m, local: false, timestamp: ts) }
        }
    }

    nonisolated static func shouldTriggerFnShift(keyCode: UInt16, flags: NSEvent.ModifierFlags, fnKeyHeld: Bool) -> (nextFnHeld: Bool, chordActive: Bool) {
        let isFn = keyCode == 63 || keyCode == 179
        let nextFn = isFn ? flags.contains(.function) : (fnKeyHeld && flags.contains(.function))
        let chord = nextFn && flags.contains(.shift) && flags.intersection([.command, .option, .control]).isEmpty
        return (nextFn, chord)
    }

    func handleEscapeOnly(local: Bool, timestamp: TimeInterval?) -> Bool {
        if OverlayEscapeStack.shared.dismissTopmostOverlay(
            quickBarVisible: panel?.isVisible == true, quickBarWindow: panel,
            dismissQuickBar: { self.hide() }, voiceTarget: VoiceEngine.shared.target,
            includeInAppModals: local || NSApp.isActive, eventTimestamp: timestamp
        ) { return true }
        if VoiceEngine.shared.isActive { return VoiceEngine.shared.handleEscape(includeInAppModals: local || NSApp.isActive, eventTimestamp: timestamp) }
        if panel?.isVisible == true { hide(); return true }
        return false
    }

    private func handle(type: NSEvent.EventType, keyCode: UInt16, flags: NSEvent.ModifierFlags, local: Bool, timestamp: TimeInterval? = nil) -> Bool {
        let fn = keyCode == 63 || keyCode == 179, shift = keyCode == 56 || keyCode == 60
        if type == .flagsChanged, fn || shift, flags.intersection([.command, .option, .control]).isEmpty {
            let st = Self.shouldTriggerFnShift(keyCode: keyCode, flags: flags, fnKeyHeld: fnKeyHeld)
            fnKeyHeld = st.nextFnHeld
            if st.chordActive { fnShiftChord = true; fnDown = nil }
            else if fnShiftChord { fnShiftChord = false; toggle() }
            else if fn && flags.contains(.function) { fnDown = Date() }
            else {
                if fn, let start = fnDown, Date().timeIntervalSince(start) < 1.2 { VoiceEngine.shared.toggle(.dictate); fnDown = nil; return true }
                fnDown = nil
            }
            return false
        }
        if type == .flagsChanged && !flags.contains(.function) { fnKeyHeld = false }
        fnDown = nil; fnShiftChord = false
        if type == .keyDown && VoiceEngine.isCancelKey(keyCode: keyCode, flags: flags) {
            return handleEscapeOnly(local: local, timestamp: timestamp)
        }
        return false
    }
}
