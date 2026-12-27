import AppKit
import QuartzCore
import SwiftUI
// MARK: - Look

// Hive's look, shared with the dashboard: obsidian surfaces, crisp neutral text, calm blue accent, Inter throughout. Dark only.
extension Color { init(hex: UInt32) { self.init(.sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255) } }
enum Ink {
    static let bg = Color(hex: 0x0E0F12), side = Color(hex: 0x121418), card = Color(hex: 0x15171C), hover = Color(hex: 0x1D2027), on = Color(hex: 0x262A34)
    static let text = Color(hex: 0xF3F4F6), muted = Color(hex: 0x9CA3AF), faint = Color(hex: 0x6B7280), line = Color(hex: 0x23262F), strong = Color(hex: 0x353A47)
    static let honey = Color(hex: 0x5B9BF8), onHoney = Color(hex: 0x07101E), honeyBg = Color(hex: 0x132036), link = Color(hex: 0x8AB8FF)
    static let alert = Color(hex: 0xF08A6C), alertBg = Color(hex: 0x2A1814), alertLine = Color(hex: 0x553026), good = Color(hex: 0x8FC79A), goodBg = Color(hex: 0x17251B), warn = Color(hex: 0xEAB354)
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
    var body: some View { Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)) }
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
        for sub in [track, ring] { sub.frame = CGRect(x: 0, y: 0, width: size, height: size); sub.path = path; sub.fillColor = nil; sub.lineWidth = 1.6; sub.contentsScale = scale; layer?.addSublayer(sub) }
        ring.lineCap = .round; ring.strokeStart = 0; ring.strokeEnd = 0.65
        setAccent(accent); ensureSpinning()
    }
    required init?(coder: NSCoder) { nil }
    func setAccent(_ accent: Bool) {
        let base = accent ? NSColor(srgbRed: 91/255, green: 155/255, blue: 248/255, alpha: 1) : NSColor(srgbRed: 156/255, green: 163/255, blue: 175/255, alpha: 1)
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

enum TaskStatusGlyph: Equatable { case running, unreadDone, readDone, waiting, error, dependency, idle }

struct TaskStatusIcon: View {
    let kind: TaskStatusGlyph
    init(_ kind: TaskStatusGlyph) { self.kind = kind }
    init(task t: TaskItem) {
        kind = t.status == "working" ? .running : (t.status == "needs" ? (t.effectiveNeedsIsError ? .error : .waiting) : (t.status == "done" ? (IdeStore.isPanelTaskUnread(t) ? .unreadDone : .readDone) : (t.status == "waiting_on" ? .dependency : .idle)))
    }
    var body: some View {
        Group {
            switch kind {
            case .running: Spinner(accent: true).accessibilityLabel("Running")
            case .unreadDone: Image(systemName: "checkmark.circle.fill").font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.good).accessibilityLabel("Completed, unread")
            case .readDone: Image(systemName: "checkmark").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint.opacity(0.62)).accessibilityLabel("Completed")
            case .waiting: Image(systemName: "exclamationmark.circle.fill").font(.system(size: 12.5, weight: .semibold)).foregroundStyle(Ink.warn).accessibilityLabel("Waiting on you")
            case .error: Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(Ink.alert).accessibilityLabel("Needs attention")
            case .dependency: Image(systemName: "clock").font(.system(size: 11, weight: .medium)).foregroundStyle(Ink.faint).accessibilityLabel("Waiting")
            case .idle: Circle().strokeBorder(Ink.strong, lineWidth: 1.4).frame(width: 7.5, height: 7.5).accessibilityHidden(true)
            }
        }.frame(width: 14, height: 14)
    }
}

struct Tag: View {
    let text: String
    var color = Ink.muted, fill = Ink.hover
    var body: some View { Text(text).font(Ink.metaFont(.semibold)).foregroundStyle(color).lineLimit(1).padding(.horizontal, 8).padding(.vertical, 3).background(fill, in: Capsule()) }
}

struct SessionBadge: View {
    let tag: SessionTag?
    var size: CGFloat = 13.5
    var body: some View {
        if let tag {
            HStack(spacing: 4) {
                if tag.isFolder { Image(systemName: "folder.fill").font(.system(size: max(11, size - 2))).accessibilityHidden(true) }
                Text(tag.name).font(inter(size, .semibold)).lineLimit(1).truncationMode(.middle)
                Text("/").font(inter(size, .regular)).foregroundStyle(Ink.faint)
            }
            .foregroundStyle(Ink.link)
            .fixedSize(horizontal: true, vertical: true)
            .help(tag.detail).accessibilityElement(children: .ignore)
            .accessibilityLabel(tag.isFolder ? "Folder \(tag.name)" : tag.name)
        }
    }
}

// The small search box at the top of a list (rules, the Marketplace).
struct FilterField: View {
    let prompt: String
    @Binding var text: String
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").font(.system(size: 12)).foregroundStyle(Ink.faint)
            TextField(prompt, text: $text).textFieldStyle(.plain).font(Ink.bodyFont)
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 12)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain())
            }
        }
        .padding(.horizontal, 11).frame(width: 220, height: 30)
        .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
    }
}

// @hive-rule:R165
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

struct Badge: View {
    let count: Int
    var body: some View { Text("\(count)").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.hover, in: Capsule()) }
}

struct SectionLabel: View {
    let text: String
    var count = 0
    var body: some View {
        HStack(spacing: 6) {
            Text(text).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.faint)
            if count > 0 { Badge(count: count) }
        }.padding(.horizontal, 10).padding(.top, 16).padding(.bottom, 5)
    }
}

func filterPill(_ title: String, count: Int = 0, active: Bool, action: @escaping () -> Void) -> some View {
    Button(action: action) {
        HStack(spacing: 6) {
            Text(title).font(Ink.metaFont(.medium)).lineLimit(1)
            if count > 0 {
                Text("\(count)").font(Ink.metaFont).foregroundStyle(active ? Ink.text : Ink.faint)
                    .padding(.horizontal, 6).padding(.vertical, 1).background(Ink.hover, in: Capsule())
            }
        }
        .foregroundStyle(active ? Ink.text : Ink.muted)
        .padding(.horizontal, 11).frame(height: 28)
        .background(active ? Ink.on : Ink.card, in: Capsule())
        .overlay(Capsule().strokeBorder(active ? Ink.strong : Ink.line))
        .contentShape(Capsule())
    }.buttonStyle(HandPlain())
}

// Whisper-quiet borderless segmented switcher for task/agent filters (zero pill outlines, constant font weight).
func quietFilterTab(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
    Button(action: action) {
        Text(title)
            .font(Ink.metaFont(.medium).monospacedDigit())
            .foregroundStyle(active ? Ink.text : Ink.muted)
            .lineLimit(1)
            .padding(.horizontal, 9).frame(height: 24)
            .background(active ? Ink.on.opacity(0.9) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
            .contentShape(RoundedRectangle(cornerRadius: 6))
    }.buttonStyle(HandPlain()).handCursor()
}

// A top-bar tab; `count` is one quiet grey number (never an alert color) for what is waiting on you.
func tabButton(_ title: String, on: Bool, count: Int = 0, urgent: Bool = false, tap: @escaping () -> Void) -> some View {
    Button(action: tap) {
        HStack(spacing: 5) {
            Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(on ? Ink.text : Ink.muted)
            if count > 0 { Text("\(count)").font(Ink.metaFont(.semibold)).foregroundStyle(urgent ? Ink.honey : Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(urgent ? Ink.honeyBg : Ink.hover, in: Capsule()) }
        }.padding(.horizontal, 11).frame(height: 28).background(on ? Ink.on : Color.clear, in: Capsule()).contentShape(Capsule())
    }.buttonStyle(HandPlain())
}

struct Card<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: .infinity, alignment: .leading)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.line))
    }
}

struct LazyCard<Content: View>: View {
    @ViewBuilder let content: Content
    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: .infinity, alignment: .leading)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.line))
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
struct TaskStatus: View {
    let t: TaskItem
    var body: some View {
        if t.status == "needs" || t.status == "working" {
            let isErr = t.status == "needs" && t.effectiveNeedsIsError
            Tag(text: t.status == "needs" ? (isErr ? "Needs attention" : (t.hasPendingApproval ? "Approval" : (t.clarifyOptions.isEmpty ? "Waiting" : "Choose"))) : "Working",
                color: isErr ? Ink.alert : Ink.honey,
                fill: isErr ? Ink.alertBg : Ink.honeyBg).fixedSize()
        }
    }
}
/// Marker protocol for the active dictation pill so Escape overlay-priority checks never treat the pill itself as an overlay above dictation.
protocol VoiceOverlayExemptPanel: AnyObject {}

/// Centralized Escape priority stack: dismisses the topmost floating overlay/modal/popover/sheet/quick-panel first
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
        // 1. Popovers and sheets sit visually topmost above everything.
        if includeInAppModals, let top = candidates.first(where: { $0.isSheet || $0.sheetParent != nil || Self.isPopoverWindow($0) }) {
            Self.dismissWindow(top); markEventConsumed(eventTimestamp); return true
        }
        // 2. Visible floating NSPanels (QuickBar when not the active voice host, lightboxes, previews, HUDs).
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
        // 3. Registered SwiftUI ModalBackdrop overlays (in-window modals).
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
struct PageColumn<Content: View>: View {
    var maxWidth: CGFloat = 720
    @ViewBuilder let content: Content
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: maxWidth, alignment: .leading).padding(.horizontal, 28).padding(.top, 6).padding(.bottom, 30).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
    }
}
struct DarkPopoverRow: View {
    let title: String
    var icon: String = "", selected = false, destructive = false, disabled = false
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if !icon.isEmpty {
                    Image(systemName: icon).font(.system(size: 12, weight: .medium))
                        .foregroundStyle(destructive ? Ink.alert : (selected ? Ink.honey : Ink.muted)).frame(width: 14)
                } else {
                    Image(systemName: selected ? "checkmark" : "")
                        .font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.honey).frame(width: 14)
                }
                Text(title).font(Ink.metaFont(.medium))
                    .foregroundStyle(disabled ? Ink.faint : (destructive ? Ink.alert : (selected ? Ink.text : Ink.muted))).lineLimit(1)
                Spacer(minLength: 6)
            }
            .padding(.horizontal, 10).padding(.vertical, 6)
            .background(selected ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7))
            .contentShape(Rectangle())
        }.buttonStyle(HandPlain()).disabled(disabled).handCursor()
    }
}

struct PendingAttachmentItem: Equatable {
    let id: Int
    let url: URL
}

struct OverflowMenuButton<MenuContent: View>: View {
    var help: String = "More actions"
    @ViewBuilder let menu: (@escaping () -> Void) -> MenuContent
    @State private var open = false
    @State private var hover = false
    var body: some View {
        Button { open.toggle() } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(open || hover ? Ink.text : Ink.muted)
                .frame(width: 28, height: 28)
                .background(open || hover ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
        }
        .buttonStyle(HandPlain()).onHover { hover = $0 }.help(help)
        .popover(isPresented: $open, arrowEdge: .bottom) {
            VStack(alignment: .leading, spacing: 3) {
                menu { open = false }
            }
            .padding(6).frame(minWidth: 184).background(Ink.card).preferredColorScheme(.dark)
        }
    }
}

final class FirstClickHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }   // one click acts, even while another app is in front
}
class QuickBarPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func noResponder(for eventSelector: Selector) {} // never trigger macOS alert beeps on floating panels
}

struct SpecialistsFooter: View {
    @ObservedObject var s: IdeStore; @State private var open = false
    var body: some View {
        if !s.specialists.isEmpty {
            let activeN = s.specialists.filter { $0.status == "active" }.count, dormantN = s.specialists.count - activeN
            let summary = [activeN > 0 ? "\(activeN) active" : "", dormantN > 0 ? "\(dormantN) dormant" : ""].filter { !$0.isEmpty }.joined(separator: ", ")
            VStack(alignment: .leading, spacing: 0) {
                Hair()
                Button { open.toggle() } label: {
                    HStack(spacing: 12) { Text(summary.isEmpty ? "\(s.specialists.count) available" : summary).font(Ink.metaFont).foregroundStyle(Ink.faint); Spacer(); HStack(spacing: 5) { Text("Specialists").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Image(systemName: open ? "chevron.up" : "chevron.down").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.muted) } }.padding(.vertical, 12).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor()
                if open {
                    Card {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(s.specialists.enumerated()), id: \.element.itemKey) { idx, sp in
                                if idx > 0 { Hair() }
                                let active = sp.status == "active", sub = !sp.description.isEmpty ? sp.description : sp.projects.joined(separator: ", ")
                                HStack(spacing: 8) {
                                    Button { s.summonSpecialist(sp) } label: {
                                        HStack(spacing: 10) {
                                            VStack(alignment: .leading, spacing: 2) { HStack(spacing: 6) { Text(sp.title).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1); if !active { Tag(text: "Dormant", color: Ink.muted, fill: Ink.hover).fixedSize() } }; if !sub.isEmpty { Text(sub).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1) } }; Spacer(minLength: 6)
                                            if sp.lastUsedAt > 0 { Text(IdeStore.ago(s.now, sp.lastUsedAt)).font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize() }
                                        }.contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor().help("Summon specialist")
                                    OverflowMenuButton(help: "Specialist actions") { close in DarkPopoverRow(title: sp.taskId > 0 ? "Open session" : "Summon", icon: sp.taskId > 0 ? "arrow.up.right" : "play") { close(); s.summonSpecialist(sp) }; if sp.id > 0 && active { DarkPopoverRow(title: "Mark dormant", icon: "moon") { close(); s.setSpecialistState(sp, status: "dormant") } }; if sp.id > 0 { Hair().padding(.vertical, 2); DarkPopoverRow(title: "Archive", icon: "archivebox", destructive: true) { close(); s.setSpecialistState(sp, status: "archived") } } }
                                }.padding(.horizontal, 12).padding(.vertical, 9).contextMenu { Button(sp.taskId > 0 ? "Open session" : "Summon") { s.summonSpecialist(sp) }; if sp.id > 0 && active { Button("Mark dormant") { s.setSpecialistState(sp, status: "dormant") } }; if sp.id > 0 { Divider(); Button("Archive", role: .destructive) { s.setSpecialistState(sp, status: "archived") } } }
                            }
                        }
                    }
                }
            }.padding(.top, 16)
        }
    }
}
