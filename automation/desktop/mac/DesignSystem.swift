import AppKit
import QuartzCore
import SwiftUI

// MARK: - Native Shell Design Tokens & Controls (QuickBar, ApprovalHUD, VoicePill, TTS Modal)

extension Color {
    init(hex: UInt32) {
        self.init(.sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255)
    }
}

enum Ink {
    static let bg = Color(hex: 0x0E0F12), side = Color(hex: 0x121418), card = Color(hex: 0x15171C), hover = Color(hex: 0x1D2027), on = Color(hex: 0x262A34)
    static let text = Color(hex: 0xF3F4F6), muted = Color(hex: 0x9CA3AF), faint = Color(hex: 0x6B7280), line = Color(hex: 0x23262F), strong = Color(hex: 0x353A47)
    static let honey = Color(hex: 0x5B9BF8), onHoney = Color(hex: 0x07101E), honeyBg = Color(hex: 0x132036), link = Color(hex: 0x8AB8FF)
    static let alert = Color(hex: 0xF08A6C), alertBg = Color(hex: 0x2A1814), alertLine = Color(hex: 0x553026), good = Color(hex: 0x8FC79A), goodBg = Color(hex: 0x17251B), warn = Color(hex: 0x5B9BF8)
    // Shared 4-step Inter type scale (matches product-design/tokens.json): 12 / 13.5 / 15 / 19.
    static let metaFont = inter(12), bodyFont = inter(13.5), subheadFont = inter(15, .semibold), titleFont = inter(19, .semibold)
    static func metaFont(_ weight: Font.Weight = .regular) -> Font { inter(12, weight) }
    static func bodyFont(_ weight: Font.Weight = .regular) -> Font { inter(13.5, weight) }
    static func subheadFont(_ weight: Font.Weight = .semibold) -> Font { inter(15, weight) }
    static func titleFont(_ weight: Font.Weight = .semibold) -> Font { inter(19, weight) }
}

func inter(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
    let name: String = switch weight {
    case .bold, .heavy, .black: "Inter-Bold"
    case .semibold: "Inter-SemiBold"
    case .medium: "Inter-Medium"
    default: "Inter-Regular"
    }
    return .custom(name, fixedSize: size)
}

func mono(_ size: CGFloat = 12) -> Font { .system(size: size, design: .monospaced) }

struct Logo: View {
    let size: CGFloat
    var body: some View {
        Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: size, height: size)
            .clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous))
    }
}

struct Hair: View { var body: some View { Rectangle().fill(Ink.line).frame(height: 1) } }

struct Spinner: View {
    var accent = false
    var body: some View { NativeSpinner(accent: accent).frame(width: 12, height: 12) }
}

private final class LayerSpinnerView: NSView {
    private let ring = CAShapeLayer(), track = CAShapeLayer()
    init(frame: NSRect, accent: Bool = false) {
        super.init(frame: frame)
        wantsLayer = true; layerContentsRedrawPolicy = .never; setAccessibilityElement(false)
        let size: CGFloat = 12, inset: CGFloat = 1.5, scale = NSScreen.main?.backingScaleFactor ?? 2.0
        let path = CGPath(ellipseIn: CGRect(x: inset, y: inset, width: size - inset * 2, height: size - inset * 2), transform: nil)
        for sub in [track, ring] {
            sub.frame = CGRect(x: 0, y: 0, width: size, height: size); sub.path = path
            sub.fillColor = nil; sub.lineWidth = 1.6; sub.contentsScale = scale; layer?.addSublayer(sub)
        }
        ring.lineCap = .round; ring.strokeStart = 0; ring.strokeEnd = 0.65
        setAccent(accent); ensureSpinning()
    }
    required init?(coder: NSCoder) { nil }
    func setAccent(_ accent: Bool) {
        let base = accent ? NSColor(srgbRed: 91 / 255, green: 155 / 255, blue: 248 / 255, alpha: 1) : NSColor(srgbRed: 156 / 255, green: 163 / 255, blue: 175 / 255, alpha: 1)
        track.strokeColor = base.withAlphaComponent(accent ? 0.24 : 0.22).cgColor
        ring.strokeColor = base.withAlphaComponent(accent ? 0.98 : 0.85).cgColor
    }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let scale = window?.backingScaleFactor { ring.contentsScale = scale; track.contentsScale = scale }
        if window != nil { ensureSpinning() }
    }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    private func ensureSpinning() {
        guard ring.animation(forKey: "spin") == nil else { return }
        let anim = CABasicAnimation(keyPath: "transform.rotation.z")
        anim.fromValue = 0.0; anim.toValue = -Double.pi * 2.0; anim.duration = 0.85; anim.repeatCount = .infinity; anim.isRemovedOnCompletion = false
        ring.add(anim, forKey: "spin")
    }
}

private struct NativeSpinner: NSViewRepresentable {
    var accent = false
    func makeNSView(context: Context) -> LayerSpinnerView { LayerSpinnerView(frame: NSRect(x: 0, y: 0, width: 12, height: 12), accent: accent) }
    func updateNSView(_ view: LayerSpinnerView, context: Context) { view.setAccent(accent) }
}

struct HandCursorModifier: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled
    @State private var pushed = false
    func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.pointerStyle(isEnabled ? .link : .default)
        } else {
            content.onHover { over in
                if over && isEnabled && !pushed { NSCursor.pointingHand.push(); pushed = true }
                else if (!over || !isEnabled) && pushed { NSCursor.pop(); pushed = false }
            }.onDisappear { if pushed { NSCursor.pop(); pushed = false } }
        }
    }
}
extension View { func handCursor() -> some View { modifier(HandCursorModifier()) } }

struct HandPlain: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label.handCursor() }
}

struct Pill: ButtonStyle {
    var primary = false
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(Ink.bodyFont(.semibold)).foregroundStyle(primary ? Ink.onHoney : Ink.text).padding(.horizontal, 14).frame(height: 30)
            .background(Capsule().fill(primary ? Ink.honey : Ink.card).padding(primary ? 0 : 1)).background(Ink.strong, in: Capsule())
            .opacity(configuration.isPressed ? 0.75 : 1).contentShape(Capsule()).handCursor()
    }
}

struct IconButton: View {
    let icon, help: String
    var on = false
    let tap: () -> Void
    @State private var over = false
    var body: some View {
        Button(action: tap) {
            Image(systemName: icon).font(.system(size: 13, weight: .medium)).foregroundStyle(on ? Ink.honey : Ink.muted)
                .frame(width: 30, height: 28).background(on || over ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 8)).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).onHover { over = $0 }.help(help)
    }
}

struct Field: View {
    let prompt: String
    @Binding var text: String
    var submit: () -> Void = {}
    @FocusState private var focus: Bool
    var body: some View {
        TextField(prompt, text: $text).textFieldStyle(.plain).font(Ink.bodyFont).focused($focus).onSubmit(submit).padding(.horizontal, 13).frame(height: 38)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(focus ? Ink.honey : Ink.strong))
    }
}

/// Marker protocol for passive floating HUDs/pills so Escape overlay-priority checks never treat them as overlays above dictation.
protocol VoiceOverlayExemptPanel: AnyObject {}

/// Centralized Escape priority stack: dismisses topmost floating overlay/modal/popover/sheet/quick-panel first
/// and consumes the key event without cancelling active voice recording or transcription underneath.
@MainActor
final class OverlayEscapeStack {
    static let shared = OverlayEscapeStack()
    private var modals: [(id: UUID, dismiss: () -> Void)] = []
    private var lastHandledEventTimestamp: TimeInterval = -1
    private init() {}

    func registerModal(id: UUID, onDismiss: @escaping () -> Void) {
        modals.removeAll { $0.id == id }
        modals.append((id, onDismiss))
    }
    func unregisterModal(id: UUID) { modals.removeAll { $0.id == id } }
    var hasRegisteredModal: Bool { !modals.isEmpty }
    func wasEventAlreadyConsumed(_ timestamp: TimeInterval?) -> Bool {
        guard let ts = timestamp, ts > 0 else { return false }
        return abs(ts - lastHandledEventTimestamp) < 0.001
    }
    func markEventConsumed(_ timestamp: TimeInterval?) {
        if let ts = timestamp, ts > 0 { lastHandledEventTimestamp = ts }
    }

    private static func isPopoverWindow(_ w: NSWindow) -> Bool {
        String(describing: type(of: w)).contains("Popover")
    }
    private static func isSystemAuxPanel(_ w: NSWindow) -> Bool {
        let name = String(describing: type(of: w))
        return name.contains("StatusBar") || name.contains("ToolTip") || name.contains("Candidate") || name.contains("TUINS")
            || w.alphaValue <= 0.01 || w.frame.width < 20 || w.frame.height < 20
    }
    private static func dismissWindow(_ w: NSWindow) {
        if let parent = w.sheetParent { parent.endSheet(w) }
        else if w.isSheet { w.close() }
        else if isPopoverWindow(w) { w.cancelOperation(nil); if w.isVisible { w.performClose(nil) } }
        else { w.cancelOperation(nil) }
        if w.isVisible { w.orderOut(nil) }
    }

    @discardableResult
    func dismissTopmostOverlay(
        quickBarVisible: Bool,
        quickBarWindow: NSWindow?,
        dismissQuickBar: () -> Void,
        voiceTarget: VoiceEngine.Target?,
        includeInAppModals: Bool = true,
        eventTimestamp: TimeInterval? = nil
    ) -> Bool {
        if wasEventAlreadyConsumed(eventTimestamp) { return true }
        let statusLevel = Int(CGWindowLevelForKey(.statusWindow))
        var seen: [ObjectIdentifier] = []
        let candidates = (NSApp.orderedWindows + NSApp.windows).filter { w in
            let oid = ObjectIdentifier(w)
            guard w.isVisible, !seen.contains(oid) else { return false }
            seen.append(oid); return true
        }
        if includeInAppModals, let top = candidates.first(where: { $0.isSheet || $0.sheetParent != nil || Self.isPopoverWindow($0) }) {
            Self.dismissWindow(top); markEventConsumed(eventTimestamp); return true
        }
        for w in candidates {
            if w is VoiceOverlayExemptPanel { continue }
            if let qb = quickBarWindow, w === qb {
                if voiceTarget != .quickBar { dismissQuickBar(); markEventConsumed(eventTimestamp); return true }
                continue
            }
            if w is NSPanel, !w.ignoresMouseEvents, !Self.isSystemAuxPanel(w), w.level.rawValue < statusLevel {
                Self.dismissWindow(w); markEventConsumed(eventTimestamp); return true
            }
        }
        if quickBarVisible && voiceTarget != .quickBar {
            dismissQuickBar(); markEventConsumed(eventTimestamp); return true
        }
        if includeInAppModals, let modal = modals.popLast() {
            modal.dismiss(); markEventConsumed(eventTimestamp); return true
        }
        return false
    }
}

struct ModalBackdrop<Content: View>: View {
    let onDismiss: () -> Void
    @ViewBuilder let content: Content
    @State private var modalId = UUID()
    var body: some View {
        ZStack {
            Color(red: 0.05, green: 0.05, blue: 0.06).opacity(0.68).ignoresSafeArea().contentShape(Rectangle()).onTapGesture(perform: onDismiss)
            content.clipShape(RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
                .shadow(color: .black.opacity(0.65), radius: 32, y: 14)
        }.frame(maxWidth: .infinity, maxHeight: .infinity).onExitCommand(perform: onDismiss)
        .onAppear { OverlayEscapeStack.shared.registerModal(id: modalId, onDismiss: onDismiss) }
        .onDisappear { OverlayEscapeStack.shared.unregisterModal(id: modalId) }
    }
}

struct PendingAttachmentItem: Equatable, Identifiable {
    let id: Int
    let url: URL
}

final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

class QuickBarPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func noResponder(for eventSelector: Selector) {}
}
