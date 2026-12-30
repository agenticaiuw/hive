import AppKit
import Foundation
import SwiftUI

struct VoiceMic: View {
    let target: VoiceEngine.Target
    @ObservedObject private var voice = VoiceEngine.shared
    var body: some View {
        let active = voice.target == target
        if active && (voice.phase == .transcribing || voice.phase == .starting) {
            Button { voice.cancelTranscription() } label: { Spinner().frame(width: 30, height: 30).contentShape(Rectangle()) }
                .buttonStyle(HandPlain()).handCursor().help("Cancel transcription (Esc)")
        } else {
            let listening = active && voice.isListening
            IconButton(icon: listening ? "stop.circle.fill" : "mic", help: listening ? "Stop dictation" : "Dictate", on: listening) { voice.toggle(target) }
                .disabled(active && voice.phase == .installing)
        }
    }
}

struct VoiceStatus: View {
    let target: VoiceEngine.Target
    var docked = false
    @ObservedObject private var voice = VoiceEngine.shared
    @State private var dismissedLocalBanner = false
    private var pill: Bool { target == .dictate }

    var body: some View {
        if target == .composer && voice.target != target && !voice.localReady && !dismissedLocalBanner {
            HStack(spacing: 8) {
                Image(systemName: "arrow.down.circle").font(.system(size: 12, weight: .medium)).foregroundStyle(Ink.honey)
                Text("Dictate offline on this Mac").font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                Button("Download local transcription model (~640 MB)") { voice.installLocal(for: .composer) }
                    .font(inter(12, .semibold)).foregroundStyle(Ink.honey).buttonStyle(HandPlain()).handCursor()
                Spacer(minLength: 0)
                Button { dismissedLocalBanner = true } label: {
                    Image(systemName: "xmark").font(.system(size: 9.5, weight: .bold)).foregroundStyle(Ink.faint)
                        .frame(width: 20, height: 20).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).help("Hide")
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
            .padding(.horizontal, docked ? 18 : 0).padding(.top, docked ? 8 : 0)
        } else if voice.target == target && voice.phase != .idle {
            HStack(spacing: 9) {
                switch voice.phase {
                case .idle: EmptyView()
                case .starting:
                    Spinner()
                    Text("Starting mic…")
                case .listening(let start):
                    HStack(spacing: 2) {
                        let lvl = CGFloat(voice.micLevel)
                        ForEach(0..<3, id: \.self) { i in
                            let h = max(4, min(14, 4 + lvl * (i == 1 ? 12 : 8)))
                            RoundedRectangle(cornerRadius: 1.5).fill(lvl > 0.04 ? Color.red : Ink.faint).frame(width: 2.5, height: h)
                        }
                    }.frame(height: 14).animation(.easeOut(duration: 0.15), value: voice.micLevel)
                    TimelineView(.periodic(from: start, by: 1)) { tick in
                        let seconds = max(0, Int(tick.date.timeIntervalSince(start)))
                        Text(String(format: "%d:%02d", seconds / 60, seconds % 60)).monospacedDigit()
                    }
                    let armed = voice.escArmedUntil.map { $0 > Date() } ?? false
                    Text(armed ? "Esc again to discard" : (pill ? "Listening (fn)" : target == .quickBar ? "Listening (fn+Shift to send)" : "Listening"))
                        .foregroundStyle(armed ? Ink.honey : Ink.text)
                case .transcribing:
                    Spinner()
                    Text(voice.transcribingProgress.isEmpty ? "Transcribing…" : voice.transcribingProgress)
                    Button { voice.cancelTranscription() } label: {
                        Text("Esc").font(mono(10.5)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 2)
                            .background(Ink.hover, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Cancel transcription (Esc)")
                case .installing:
                    Spinner()
                    Text("Downloading voice model (~640 MB)…")
                case .micDenied:
                    Text(pill ? "Allow mic in Settings" : "Allow mic in System Settings").foregroundStyle(Ink.muted)
                    Button(pill ? "Open Settings" : "Open Mic Settings") { voice.openMicSettings() }
                        .foregroundStyle(Ink.honey).fixedSize()
                case .relaunchNeeded:
                    Text("Hive updated — relaunch for mic").foregroundStyle(Ink.muted)
                    Button("Relaunch") { voice.relaunchInstalledApp() }.foregroundStyle(Ink.honey).fixedSize()
                case .notice(let note):
                    Text(note).foregroundStyle(Ink.muted)
                    if !voice.noticeIsInputIssue && !voice.localReady {
                        Button(pill ? "Download" : "Download (~640 MB)") { voice.installLocal() }
                            .help("Download local voice model (~640 MB)").foregroundStyle(Ink.honey).fixedSize()
                    }
                    Button(voice.noticeIsInputIssue ? (pill ? "Input Settings" : "Sound Input") : (pill ? "Settings" : "Voice Settings")) {
                        if voice.noticeIsInputIssue { voice.openInputSettings() } else { voice.openSettings() }
                    }.foregroundStyle(Ink.honey).fixedSize()
                case .done(let label):
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(Ink.good)
                    Text(label).fixedSize()
                case .manual(let words):
                    Text("Saved — couldn’t copy").foregroundStyle(Ink.muted)
                    Button("Copy") { voice.copyManually(words) }.foregroundStyle(Ink.honey).fixedSize()
                case .retry(let wav, let dest):
                    Text("Audio saved — retry?").foregroundStyle(Ink.muted)
                    Button("Retry") { voice.retry(wav, destination: dest) }.foregroundStyle(Ink.honey).fixedSize()
                }
                if !pill || !voice.phase.hidesClose {
                    Button { voice.cancelAll() } label: {
                        Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(Ink.muted)
                            .frame(width: 22, height: 22).contentShape(Rectangle())
                    }.help(voice.phase == .installing ? "Hide" : "Cancel (Esc)")
                }
            }
            .buttonStyle(HandPlain()).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
            .padding(.horizontal, pill ? 16 : (docked ? 18 : 16)).padding(.top, docked ? 8 : 0).padding(.bottom, target == .quickBar ? 12 : 0)
            .onAppear { if target == .quickBar { QuickBar.shared.resize() } }
            .onDisappear { if target == .quickBar { QuickBar.shared.resize() } }
        }
    }
}

final class VoicePillPanel: QuickBarPanel, VoiceOverlayExemptPanel {
    override var canBecomeKey: Bool { false }
    private var draggedCenter: NSPoint?
    private var dragDownScreen: NSPoint?
    private var dragStartOrigin: NSPoint?
    private var didDrag = false

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 260, height: 44), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        isFloatingPanel = true; becomesKeyOnlyIfNeeded = true; hidesOnDeactivate = false; isMovable = true; isMovableByWindowBackground = false
        isOpaque = false; backgroundColor = .clear; hasShadow = true
        contentView = FirstClickHostingView(rootView: VoiceStatus(target: .dictate).frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.strong)).preferredColorScheme(.dark))
    }

    override func cancelOperation(_ sender: Any?) { _ = VoiceEngine.shared.handleEscape(eventTimestamp: NSApp.currentEvent?.timestamp) }
    override func keyDown(with event: NSEvent) {
        if VoiceEngine.isCancelKey(keyCode: event.keyCode, flags: event.modifierFlags),
           VoiceEngine.shared.handleEscape(eventTimestamp: event.timestamp) { return }
        super.keyDown(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        switch event.type {
        case .leftMouseDown: dragDownScreen = NSEvent.mouseLocation; dragStartOrigin = frame.origin; didDrag = false; super.sendEvent(event)
        case .leftMouseDragged:
            if let down = dragDownScreen, let origin = dragStartOrigin {
                let cur = NSEvent.mouseLocation, dx = cur.x - down.x, dy = cur.y - down.y
                if didDrag || hypot(dx, dy) >= 3 { didDrag = true; setFrameOrigin(NSPoint(x: origin.x + dx, y: origin.y + dy)); draggedCenter = NSPoint(x: frame.midX, y: frame.midY); return }
            }
            super.sendEvent(event)
        case .leftMouseUp:
            let wasDrag = didDrag; dragDownScreen = nil; dragStartOrigin = nil; didDrag = false
            if wasDrag {
                if let c = NSEvent.mouseEvent(with: .leftMouseUp, location: NSPoint(x: -1000, y: -1000), modifierFlags: event.modifierFlags, timestamp: event.timestamp, windowNumber: windowNumber, context: nil, eventNumber: event.eventNumber, clickCount: 1, pressure: 0) { super.sendEvent(c) }
                return
            }
            super.sendEvent(event)
        default: super.sendEvent(event)
        }
    }

    private func targetSize(for phase: VoiceEngine.Phase, bounds: NSRect) -> NSSize {
        switch phase {
        case .idle, .starting: NSSize(width: min(215, bounds.width - 32), height: 44)
        case .transcribing: NSSize(width: min(VoiceEngine.shared.transcribingProgress.isEmpty ? 244 : 292, bounds.width - 32), height: 44)
        case .listening, .retry: NSSize(width: min(286, bounds.width - 32), height: 44)
        case .done(let label): NSSize(width: min(label.count > 20 ? 280 : 215, bounds.width - 32), height: 44)
        case .notice(let note): NSSize(width: min(max(370, CGFloat(note.count) * 7.2 + 150), min(580, bounds.width - 32)), height: 46)
        default: NSSize(width: min(370, bounds.width - 32), height: 46)
        }
    }

    func show(for phase: VoiceEngine.Phase) { draggedCenter = nil; updateLayout(for: phase); orderFrontRegardless() }

    func updateLayout(for phase: VoiceEngine.Phase) {
        let screen = NSScreen.screens.first { $0.frame.contains(draggedCenter ?? NSEvent.mouseLocation) } ?? NSScreen.main
        guard let bounds = screen?.visibleFrame else { return }
        let size = targetSize(for: phase, bounds: bounds), center = draggedCenter ?? NSPoint(x: bounds.midX, y: bounds.midY)
        let minX = bounds.minX + 16, maxX = max(minX, bounds.maxX - size.width - 16), minY = bounds.minY + 24, maxY = max(minY, bounds.maxY - size.height - 24)
        let origin = NSPoint(x: min(maxX, max(minX, center.x - size.width / 2)), y: min(maxY, max(minY, center.y - size.height / 2)))
        setFrame(NSRect(origin: origin, size: size), display: true, animate: isVisible)
    }

    func hide() { draggedCenter = nil; orderOut(nil) }
}
