import AppKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers
import WebKit

enum QuickBarAttachments {
    static func directory() throws -> URL {
        let url = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hive/Attachments", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
    static func copy(_ source: URL) throws -> URL {
        let scoped = source.startAccessingSecurityScopedResource(); defer { if scoped { source.stopAccessingSecurityScopedResource() } }
        let resolved = source.standardizedFileURL
        let folder = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appendingPathComponent(resolved.lastPathComponent.isEmpty ? source.lastPathComponent : resolved.lastPathComponent)
        try FileManager.default.copyItem(at: resolved, to: target)
        return target
    }
    static func save(_ data: Data, extension ext: String) throws -> URL {
        let url = try directory().appendingPathComponent("Screenshot-\(UUID().uuidString).\(ext)")
        try data.write(to: url, options: .atomic)
        return url
    }
    static func attachFromItemProviders(_ providers: [NSItemProvider], attach: @escaping (URL) -> Void, failed: @escaping () -> Void) -> Bool {
        var handled = false
        for provider in providers {
            if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                handled = true
                provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                    let resolved: URL? = {
                        if let u = item as? URL { return u }
                        if let u = item as? NSURL { return u as URL }
                        if let d = item as? Data { return URL(dataRepresentation: d, relativeTo: nil) ?? String(data: d, encoding: .utf8).flatMap { URL(string: $0.trimmingCharacters(in: .whitespacesAndNewlines)) } }
                        if let s = item as? String { return URL(string: s.trimmingCharacters(in: .whitespacesAndNewlines)) }
                        return nil
                    }()
                    if let url = resolved, url.isFileURL {
                        var isDir: ObjCBool = false
                        if url.hasDirectoryPath || (FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue) {
                            DispatchQueue.main.async { attach(url.standardizedFileURL) }; return
                        }
                        if let saved = try? copy(url) { DispatchQueue.main.async { attach(saved) }; return }
                    }
                    DispatchQueue.main.async { failed() }
                }
            } else if let type = provider.registeredTypeIdentifiers.compactMap({ UTType($0) }).first(where: { $0.conforms(to: .image) }) {
                handled = true
                provider.loadDataRepresentation(forTypeIdentifier: type.identifier) { data, _ in
                    if let data, !data.isEmpty, let saved = try? save(data, extension: type.preferredFilenameExtension ?? "png") {
                        DispatchQueue.main.async { attach(saved) }; return
                    }
                    provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                        if let url, let saved = try? copy(url) { DispatchQueue.main.async { attach(saved) } }
                        else { DispatchQueue.main.async { failed() } }
                    }
                }
            }
        }
        return handled
    }
}

final class EscapePanel: QuickBarPanel {
    var onEscape: (() -> Void)?
    private var dragDown: NSPoint?, dragOrigin: NSPoint?, dragging = false
    override func cancelOperation(_ sender: Any?) { onEscape?() }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let tv = firstResponder as? QuickBarTextView, tv.handleUndoRedoKey(event) { return true }
        return super.performKeyEquivalent(with: event)
    }
    override func keyDown(with event: NSEvent) {
        if VoiceEngine.isCancelKey(keyCode: event.keyCode, flags: event.modifierFlags) { onEscape?(); return }
        super.keyDown(with: event)
    }
    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown:
            var cur = contentView?.hitTest(event.locationInWindow), inInteractive = false
            while let v = cur { if v is NSTextView || v is NSTextField || v is WKWebView { inInteractive = true; break }; cur = v.superview }
            dragDown = inInteractive ? nil : NSEvent.mouseLocation; dragOrigin = frame.origin; dragging = false
            super.sendEvent(event)
        case .leftMouseDragged:
            if let d = dragDown, let o = dragOrigin {
                let c = NSEvent.mouseLocation, dx = c.x - d.x, dy = c.y - d.y
                if dragging || hypot(dx, dy) >= 4 { dragging = true; setFrameOrigin(NSPoint(x: o.x + dx, y: o.y + dy)); return }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let was = dragging; dragDown = nil; dragOrigin = nil; dragging = false
            if was {
                if let c = NSEvent.mouseEvent(with: .leftMouseUp, location: NSPoint(x: -1000, y: -1000), modifierFlags: event.modifierFlags, timestamp: event.timestamp, windowNumber: windowNumber, context: nil, eventNumber: event.eventNumber, clickCount: 1, pressure: 0) { super.sendEvent(c) }
                return
            }
            super.sendEvent(event)
        default: super.sendEvent(event)
        }
    }
}

extension QuickBar {
    private func ensurePanel() -> EscapePanel {
        if let p = panel { return p }
        let p = EscapePanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 64), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.level = .floating; p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        p.isFloatingPanel = true; p.hidesOnDeactivate = false; p.isOpaque = false
        p.backgroundColor = .clear; p.hasShadow = true; p.isMovable = true; p.isMovableByWindowBackground = true
        p.onEscape = { [weak self] in _ = self?.handleEscapeOnly(local: true, timestamp: NSApp.currentEvent?.timestamp) }
        let hv = NSHostingView(rootView: QuickBarView(b: self)); p.contentView = hv
        panel = p; host = hv; return p
    }

    func resize(animated: Bool = false) {
        DispatchQueue.main.async { [weak self] in
            guard let self, let p = self.panel, let hv = self.host else { return }
            hv.layoutSubtreeIfNeeded()
            let sz = Self.panelSize(hasWidget: self.hasWidget, fittingHeight: hv.fittingSize.height)
            let vf = (p.screen ?? NSScreen.main)?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
            let x = min(max(vf.minX + 16, p.frame.midX - sz.width / 2), vf.maxX - sz.width - 16)
            let target = NSRect(x: x, y: max(vf.minY + 16, p.frame.maxY - sz.height), width: sz.width, height: sz.height)
            if animated { NSAnimationContext.runAnimationGroup { $0.duration = 0.22; p.animator().setFrame(target, display: true) } } else { p.setFrame(target, display: true) }
        }
    }

    func toggle() {
        let v = VoiceEngine.shared
        switch Self.resolveFnShift(visible: panel?.isVisible == true, quickBarListening: v.target == .quickBar && v.isListening, anyListening: v.isListening) {
        case .finishAndSubmit: v.finishQuickBarAndSubmit(); return
        case .stopDictation: v.toggle(.dictate); return
        case .hide: hide(); return
        case .openAndListen: break
        }
        let keepPending = !Self.shouldClearStaleReplyOnOpen(sending: sending, unseenFinishedAt: unseenFinishedAt)
        let showingUnseenReply = keepPending && !sending && unseenFinishedAt != nil
        if !keepPending { resetPreviousReply() }
        unseenFinishedAt = nil
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel(); position(panel: p); p.makeKeyAndOrderFront(nil)
        installOutsideClickDismiss()
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in if let self, let f = self.textField { self.panel?.makeFirstResponder(f) } }
        if !showingUnseenReply && !v.isActive { v.toggle(.quickBar) }
    }

    func openFromWakeWord(question: String?) {
        let q = (question ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !sending { resetPreviousReply() }
        if let app = NSWorkspace.shared.frontmostApplication?.localizedName, !app.isEmpty, app != "Hive" { frontApp = app }
        let p = ensurePanel(); position(panel: p); p.makeKeyAndOrderFront(nil)
        installOutsideClickDismiss()
        if let f = textField { p.makeFirstResponder(f) }
        DispatchQueue.main.async { [weak self] in if let self, let f = self.textField { self.panel?.makeFirstResponder(f) } }
        if q.isEmpty { if !VoiceEngine.shared.isActive { VoiceEngine.shared.toggle(.quickBar) } }
        else { text = q; send() }
    }

    private func installOutsideClickDismiss() {
        removeOutsideClickDismiss()
        outsideLocalMon = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] ev in
            guard let self, let p = self.panel, p.isVisible else { return ev }
            if ev.window !== p && !(VoiceEngine.shared.target == .quickBar && VoiceEngine.shared.isActive) { self.hide(); return nil }
            return ev
        }
        outsideGlobalMon = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] _ in
            guard let self, let p = self.panel, p.isVisible else { return }
            if !p.frame.contains(NSEvent.mouseLocation) && !(VoiceEngine.shared.target == .quickBar && VoiceEngine.shared.isActive) {
                Task { @MainActor in self.hide() }
            }
        }
    }

    private func removeOutsideClickDismiss() {
        if let m = outsideLocalMon { NSEvent.removeMonitor(m); outsideLocalMon = nil }
        if let m = outsideGlobalMon { NSEvent.removeMonitor(m); outsideGlobalMon = nil }
    }

    private func position(panel p: EscapePanel) {
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        let vf = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        host?.layoutSubtreeIfNeeded()
        let sz = Self.panelSize(hasWidget: hasWidget, fittingHeight: host?.fittingSize.height ?? 64)
        p.setFrame(NSRect(x: vf.midX - sz.width / 2, y: max(vf.minY + 16, vf.origin.y + vf.height * 0.72 - sz.height), width: sz.width, height: sz.height), display: true)
    }

    func hide() {
        removeOutsideClickDismiss()
        if VoiceEngine.shared.target == .quickBar { VoiceEngine.shared.cancel() }
        panel?.orderOut(nil)
        if !sending && (!reply.isEmpty || hasWidget) && unseenFinishedAt == nil { unseenFinishedAt = Date() }
    }
}
