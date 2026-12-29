import Foundation
import SwiftUI

/// Antigravity-style send button with hover selector for Send now (↵) vs Queue (⌥↵) while an agent is working.
struct ComposerSendQueueButton: View {
    enum Mode: String, CaseIterable, Identifiable {
        case sendNow
        case queue
        var id: String { rawValue }
        var title: String { self == .sendNow ? "Send now" : "Queue" }
        var shortcut: String { self == .sendNow ? "↵" : "⌥↵" }
        var icon: String { self == .sendNow ? "arrow.up" : "clock" }
    }

    let blank: Bool
    let canQueue: Bool
    let onSendNow: () -> Void
    let onQueue: () -> Void

    @State private var hoveringTrigger = false
    @State private var hoveringMenu = false
    @State private var menuOpen = false
    @State private var hoveredMode: Mode? = nil
    @State private var closeTask: DispatchWorkItem? = nil

    static let closeGraceSeconds: TimeInterval = 0.12
    static func shouldOpenMenu(canQueue: Bool, hoveringTrigger: Bool, hoveringMenu: Bool) -> Bool {
        canQueue && (hoveringTrigger || hoveringMenu)
    }

    var body: some View {
        ZStack {
            Button {
                guard !blank else { return }
                closeImmediately()
                onSendNow()
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 13, weight: .bold))
                    .foregroundStyle(blank ? Ink.honey : Ink.onHoney)
                    .frame(width: 30, height: 30)
                    .background(blank ? Ink.honey.opacity(0.28) : Ink.honey, in: Circle())
            }
            .buttonStyle(HandPlain())
            .disabled(blank)
        }
        .frame(width: 30, height: 30)
        .contentShape(Circle())
        .onHover { setHover(trigger: $0) }
        .help(canQueue ? "" : "Send")
        .accessibilityLabel(canQueue ? "Send or queue message" : "Send")
        .accessibilityHint(canQueue ? "Return to send now, Option-Return to queue" : "")
        .overlay(alignment: .bottomTrailing) {
            if canQueue && menuOpen {
                VStack(alignment: .trailing, spacing: 0) {
                    hoverMenu
                    Color.clear.frame(width: 176, height: 6).contentShape(Rectangle())
                }
                .fixedSize()
                .onHover { setHover(menu: $0) }
                .padding(.bottom, 30)
                .transition(.opacity)
            }
        }
        .zIndex(30)
        .onChange(of: canQueue) { _, allowed in
            if !allowed { closeImmediately() }
        }
        .onDisappear { closeImmediately() }
    }

    private var hoverMenu: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(Mode.allCases) { mode in
                optionRow(mode)
            }
        }
        .padding(4)
        .frame(width: 176)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
        .shadow(color: .black.opacity(0.42), radius: 14, y: 6)
    }

    private func optionRow(_ mode: Mode) -> some View {
        let activeHover = !blank && hoveredMode == mode
        let isDefault = mode == .sendNow
        return Button {
            guard !blank else { return }
            closeImmediately()
            if mode == .queue { onQueue() } else { onSendNow() }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: mode.icon)
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(blank ? Ink.faint : (isDefault ? Ink.honey : Ink.muted))
                    .frame(width: 14)
                Text(mode.title)
                    .font(Ink.metaFont(.medium))
                    .foregroundStyle(blank ? Ink.faint : Ink.text)
                    .lineLimit(1)
                Spacer(minLength: 6)
                Text(mode.shortcut)
                    .font(mono(10.5))
                    .foregroundStyle(blank ? Ink.faint.opacity(0.75) : Ink.muted)
                    .padding(.horizontal, 5)
                    .padding(.vertical, 2)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 4))
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .background(activeHover ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
        }
        .buttonStyle(HandPlain())
        .handCursor()
        .disabled(blank)
        .onHover { over in
            hoveredMode = over ? mode : (hoveredMode == mode ? nil : hoveredMode)
        }
    }

    private func setHover(trigger: Bool? = nil, menu: Bool? = nil) {
        if let trigger { hoveringTrigger = trigger }
        if let menu { hoveringMenu = menu }
        closeTask?.cancel(); closeTask = nil
        guard canQueue else {
            menuOpen = false; hoveredMode = nil
            return
        }
        if Self.shouldOpenMenu(canQueue: canQueue, hoveringTrigger: hoveringTrigger, hoveringMenu: hoveringMenu) {
            if !menuOpen { menuOpen = true }
        } else {
            let work = DispatchWorkItem {
                if !hoveringTrigger && !hoveringMenu {
                    menuOpen = false
                    hoveredMode = nil
                }
            }
            closeTask = work
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.closeGraceSeconds, execute: work)
        }
    }

    private func closeImmediately() {
        closeTask?.cancel(); closeTask = nil
        hoveringTrigger = false; hoveringMenu = false; menuOpen = false; hoveredMode = nil
    }
}
