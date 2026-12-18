import AppKit
import SwiftUI
// MARK: - Look

// Hive's look, shared with the dashboard: warm ink, cream text, honey for the one main action, Inter throughout. Dark only.
extension Color { init(hex: UInt32) { self.init(.sRGB, red: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255) } }
enum Ink {
    static let bg = Color(hex: 0x14110F), side = Color(hex: 0x181512), card = Color(hex: 0x1C1916), hover = Color(hex: 0x25211D), on = Color(hex: 0x2F2A25)
    static let text = Color(hex: 0xF6F1E6), muted = Color(hex: 0xB5ADA2), faint = Color(hex: 0x8A8277), line = Color(hex: 0x2D2924), strong = Color(hex: 0x48413A)
    static let honey = Color(hex: 0xF0B43A), onHoney = Color(hex: 0x1D1404), honeyBg = Color(hex: 0x2B2212), link = Color(hex: 0xE8C58C)
    static let alert = Color(hex: 0xF08A6C), alertBg = Color(hex: 0x2A1814), alertLine = Color(hex: 0x553026), good = Color(hex: 0x8FC79A), goodBg = Color(hex: 0x17251B)
}
func inter(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font { .custom("Inter", fixedSize: size).weight(weight) }
func mono(_ size: CGFloat = 12) -> Font { .system(size: size, design: .monospaced) }

struct Logo: View {
    let size: CGFloat
    var body: some View { Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: size, height: size).clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)) }
}
struct Hair: View { var body: some View { Rectangle().fill(Ink.line).frame(height: 1) } }

struct Spinner: View {
    var body: some View { NativeSpinner().frame(width: 11, height: 11) }
}

private struct NativeSpinner: NSViewRepresentable {
    func makeNSView(context: Context) -> NSProgressIndicator {
        let view = NSProgressIndicator()
        view.style = .spinning; view.controlSize = .small; view.isIndeterminate = true
        view.startAnimation(nil)
        return view
    }
    func updateNSView(_ view: NSProgressIndicator, context: Context) {}
}

struct Tag: View {
    let text: String
    var color = Ink.muted, fill = Ink.hover
    var body: some View { Text(text).font(inter(11.5, .semibold)).foregroundStyle(color).lineLimit(1).padding(.horizontal, 8).padding(.vertical, 3).background(fill, in: Capsule()) }
}

// The small search box at the top of a list (rules, the Marketplace).
struct FilterField: View {
    let prompt: String
    @Binding var text: String
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").font(.system(size: 11.5)).foregroundStyle(Ink.faint)
            TextField(prompt, text: $text).textFieldStyle(.plain).font(inter(13))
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
        configuration.label.font(inter(13, .semibold)).foregroundStyle(primary ? Ink.onHoney : Ink.text).padding(.horizontal, 14).frame(height: 30)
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
    var body: some View { Text("\(count)").font(inter(11, .semibold)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.hover, in: Capsule()) }
}

struct SectionLabel: View {
    let text: String
    var count = 0
    var body: some View {
        HStack(spacing: 6) {
            Text(text).font(inter(12, .semibold)).foregroundStyle(Ink.faint)
            if count > 0 { Badge(count: count) }
        }.padding(.horizontal, 10).padding(.top, 16).padding(.bottom, 5)
    }
}

// Removing takes two clicks: ✕, then a red Delete.
struct DeleteButton: View {
    let armed: Bool
    let tap: () -> Void
    var body: some View {
        Button(action: tap) {
            Text(armed ? "Delete" : "✕").font(inter(11.5, armed ? .semibold : .regular)).foregroundStyle(armed ? Ink.alert : Ink.faint)
                .padding(.horizontal, 7).padding(.vertical, 2).background(armed ? Ink.alertBg : Color.clear, in: Capsule()).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
}

func filterPill(_ title: String, count: Int = 0, active: Bool, action: @escaping () -> Void) -> some View {
    Button(action: action) {
        HStack(spacing: 6) {
            Text(title).font(inter(12.5, active ? .semibold : .medium)).lineLimit(1)
            if count > 0 {
                Text("\(count)").font(inter(11)).foregroundStyle(active ? Ink.text : Ink.faint)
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

// A top-bar tab; `count` is one quiet grey number (never an alert color) for what is waiting on you.
func tabButton(_ title: String, on: Bool, count: Int = 0, urgent: Bool = false, tap: @escaping () -> Void) -> some View {
    Button(action: tap) {
        HStack(spacing: 5) {
            Text(title).font(inter(13, on ? .semibold : .regular)).foregroundStyle(on ? Ink.text : Ink.muted)
            if count > 0 { Text("\(count)").font(inter(11, .semibold)).foregroundStyle(urgent ? Ink.honey : Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(urgent ? Ink.honeyBg : Ink.hover, in: Capsule()) }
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

struct Field: View {
    let prompt: String
    @Binding var text: String
    var submit: () -> Void = {}
    @FocusState private var focus: Bool
    var body: some View {
        TextField(prompt, text: $text).textFieldStyle(.plain).font(inter(14)).focused($focus).onSubmit(submit).padding(.horizontal, 13).frame(height: 38)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(focus ? Ink.honey : Ink.strong))
    }
}
struct TaskStatus: View {
    let t: TaskItem
    var body: some View {
        let isErr = t.status == "needs" && t.effectiveNeedsIsError
        Tag(text: t.status == "needs" ? (isErr ? "Needs attention" : (t.clarifyOptions.isEmpty ? "Needs reply" : "Choose")) : t.status.capitalized,
            color: (t.status == "working" || (t.status == "needs" && !isErr)) ? Ink.honey : isErr ? Ink.alert : Ink.muted,
            fill: (t.status == "working" || (t.status == "needs" && !isErr)) ? Ink.honeyBg : isErr ? Ink.alertBg : Ink.hover).fixedSize()
    }
}
struct ModalBackdrop<Content: View>: View {
    let onDismiss: () -> Void
    @ViewBuilder let content: Content
    var body: some View {
        ZStack {
            Color.black.opacity(0.48).ignoresSafeArea().contentShape(Rectangle()).onTapGesture(perform: onDismiss)
            content.clipShape(RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
                .shadow(color: .black.opacity(0.55), radius: 28, y: 12)
        }.frame(maxWidth: .infinity, maxHeight: .infinity).onExitCommand(perform: onDismiss)
    }
}
struct PageColumn<Content: View>: View {
    var maxWidth: CGFloat = 720
    @ViewBuilder let content: Content
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { content }.frame(maxWidth: maxWidth, alignment: .leading).padding(.horizontal, 28).padding(.top, 6).padding(.bottom, 30).frame(maxWidth: .infinity)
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
