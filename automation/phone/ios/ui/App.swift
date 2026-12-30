// HiveApp framework: Theme, App Store entry, AppIntents/Shortcuts, and SwiftUI settings sheets.
import AppIntents
import Foundation
import SwiftUI
import UIKit

enum HiveTheme {
    static func ui(_ h: UInt32) -> UIColor { UIColor(red: CGFloat(h >> 16 & 255) / 255, green: CGFloat(h >> 8 & 255) / 255, blue: CGFloat(h & 255) / 255, alpha: 1) }
    static func color(_ h: UInt32) -> Color { Color(red: Double(h >> 16 & 255) / 255, green: Double(h >> 8 & 255) / 255, blue: Double(h & 255) / 255) }
    // Hive Obsidian-Blue palette (matches product-design/web/app.css & DesignSystem.swift; zero yellow).
    static let bgHex: UInt32 = 0x0D0F13, surfaceHex: UInt32 = 0x15171C, lineHex: UInt32 = 0x23262F, strongHex: UInt32 = 0x353A47
    static let fgHex: UInt32 = 0xF3F4F6, mutedHex: UInt32 = 0x9CA3AF, faintHex: UInt32 = 0x6B7280, accentHex: UInt32 = 0x5B9BF8, onAccentHex: UInt32 = 0x07101E, alertHex: UInt32 = 0xF08A6C
    static let bg = color(bgHex), card = color(surfaceHex), line = color(lineHex), fg = color(fgHex), muted = color(mutedHex), accent = color(accentHex), onAccent = color(onAccentHex), alert = color(alertHex)
    // Shared 4-step type scale (matches DesignSystem.swift & tokens.json): 12 / 13.5 / 15 / 19.
    static func metaFont(_ w: Font.Weight = .regular) -> Font { .system(size: 12, weight: w) }; static func bodyFont(_ w: Font.Weight = .regular) -> Font { .system(size: 13.5, weight: w) }
    static func subheadFont(_ w: Font.Weight = .semibold) -> Font { .system(size: 15, weight: w) }; static func titleFont(_ w: Font.Weight = .semibold) -> Font { .system(size: 19, weight: w) }
}

#if HIVE_APPSTORE
@main
struct HiveAppStoreApp: App {
    init() {
        Link.shared.start()
    }

    var body: some Scene {
        WindowGroup {
            DashboardContainerView()
                .ignoresSafeArea()
                .preferredColorScheme(.dark)
                .onOpenURL { url in
                    _ = Link.shared.handleOpenURL(url)
                }
        }
    }
}

private struct DashboardContainerView: UIViewControllerRepresentable {
    func makeUIViewController(context: Context) -> Dashboard { Dashboard() }
    func updateUIViewController(_ uiViewController: Dashboard, context: Context) {}
}
#endif

// MARK: - App Intents & Vocal Shortcuts (kept in App.swift for -emit-const-values-path extraction)

public struct AskHiveIntent: AppIntent {
    public static var title: LocalizedStringResource = "Ask Hive"
    public static var description = IntentDescription("Send a voice or text request directly to Hive without opening the app.")
    public static var openAppWhenRun: Bool = false
    @Parameter(title: "Request", requestValueDialog: "What should Hive do?") public var request: String
    public init() {}
    public func perform() async throws -> some IntentResult & ProvidesDialog { .result(dialog: IntentDialog(stringLiteral: await Link.shared.sendVoiceRequest(request))) }
}

public struct StartHiveVoiceIntent: AppIntent {
    public static var title: LocalizedStringResource = "Listen with Hive"
    public static var description = IntentDescription("Open Hive directly into hands-free voice listening for live conversation.")
    public static var openAppWhenRun: Bool = true
    public init() {}
    @MainActor
    public func perform() async throws -> some IntentResult & ProvidesDialog {
        WakeWordListener.shared.setEnabled(true) { _ in }
        return .result(dialog: IntentDialog("Hive is listening."))
    }
}

#if !HIVE_APPSTORE
public struct StartPhoneControlIntent: AppIntent {
    public static var title: LocalizedStringResource = "Start Phone Control"
    public static var description = IntentDescription("Enable on-demand Hive iPhone screen automation for the current session.")
    public static var openAppWhenRun: Bool = true
    public init() {}
    @MainActor
    public func perform() async throws -> some IntentResult & ProvidesDialog {
        Link.shared.requestPhoneControl()
        return .result(dialog: IntentDialog("Starting Hive Phone Control."))
    }
}
#endif

public struct HiveShortcuts: AppShortcutsProvider {
    public static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: AskHiveIntent(),
            phrases: ["Ask \(.applicationName)", "Tell \(.applicationName)", "Hey \(.applicationName)"],
            shortTitle: "Ask Hive",
            systemImageName: "text.bubble"
        )
        AppShortcut(
            intent: StartHiveVoiceIntent(),
            phrases: ["Listen with \(.applicationName)", "Talk to \(.applicationName)"],
            shortTitle: "Listen with Hive",
            systemImageName: "waveform.badge.mic"
        )
#if !HIVE_APPSTORE
        AppShortcut(
            intent: StartPhoneControlIntent(),
            phrases: ["Start phone control in \(.applicationName)", "Enable \(.applicationName) automation"],
            shortTitle: "Start Phone Control",
            systemImageName: "iphone.radiowaves.left.and.right"
        )
#endif
    }
}

// MARK: - Native Sheets

#if !HIVE_APPSTORE
struct PhoneControlSheet: View {
    let onStart: () -> Void
    let onDismiss: () -> Void
    @State private var autoStart = Link.shared.autoStartPhoneControl
    private var active: Bool { Link.shared.calls != nil }
    private var starting: Bool { Link.shared.phoneControlRequested && !active }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text("Phone Control").font(HiveTheme.titleFont()).foregroundStyle(HiveTheme.fg)
                    Spacer()
                    Button("Done", action: onDismiss).font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted)
                }
                VStack(alignment: .leading, spacing: 10) {
                    Text(active ? "Active for this session" : (starting ? (Link.shared.control.isEmpty ? "Starting…" : Link.shared.control) : "Off by default")).font(HiveTheme.bodyFont(.semibold)).foregroundStyle(active ? HiveTheme.accent : HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    Text("Phone automation stays off on normal app launch so Hive never dims your screen unexpectedly. Start it on demand via the button below, the Start Phone Control Shortcut, or hive://phone-control. Developer Mode ON alone does not pair this iPhone: tap into Developer Mode > to approve Pair with Hive (Local Network + Wi-Fi on), or connect once to your Mac over USB.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    if !active {
                        Button(action: onStart) {
                            HStack {
                                Image(systemName: "iphone.radiowaves.left.and.right")
                                Text(starting ? "Retry Phone Control" : "Start Phone Control").font(HiveTheme.subheadFont())
                            }.frame(maxWidth: .infinity).padding(.vertical, 12)
                                .background(HiveTheme.accent, in: Capsule()).foregroundStyle(HiveTheme.onAccent)
                        }
                    }
                    Toggle(isOn: $autoStart) {
                        Text("Allow agents to start phone control on demand").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
                    }.tint(HiveTheme.accent).onChange(of: autoStart) { _, v in Link.shared.autoStartPhoneControl = v }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}
#endif

struct VoiceWakeWordSheet: View {
    let onOpenVocalShortcuts: () -> Void
    let onDownloadModel: () -> Void
    let onToggleContinuous: (Bool) -> Void
    let onDismiss: () -> Void
    @ObservedObject private var wake = WakeWordListener.shared
    @State private var showBackground = WakeWordListener.shared.active
    @State private var testStatus = ""

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text("Wake Word & Shortcuts").font(HiveTheme.titleFont()).foregroundStyle(HiveTheme.fg)
                    Spacer()
                    Button("Done", action: onDismiss).font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted)
                }
                VStack(alignment: .leading, spacing: 10) {
                    Text("Works with Hive closed").font(HiveTheme.bodyFont(.semibold)).foregroundStyle(HiveTheme.accent)
                    Text("Bind any custom wake phrase via iOS Vocal Shortcuts or Apple Shortcuts — iOS triggers Ask Hive silently with zero background mic.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    Button(action: onOpenVocalShortcuts) {
                        HStack {
                            Image(systemName: "waveform.badge.mic")
                            Text("Set Up Wake Word in Vocal Shortcuts").font(HiveTheme.subheadFont())
                        }.frame(maxWidth: .infinity).padding(.vertical, 12)
                            .background(HiveTheme.accent, in: Capsule()).foregroundStyle(HiveTheme.onAccent)
                    }
                    Text("In Vocal Shortcuts: Add Action → Shortcuts → Ask Hive (silent background) or Listen with Hive (live voice) → speak your wake phrase.").font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    Button {
                        testStatus = "Testing Ask Hive shortcut…"
                        Task {
                            let res = await Link.shared.sendVoiceRequest("Quick voice shortcut check")
                            await MainActor.run { testStatus = res }
                        }
                    } label: {
                        HStack {
                            Image(systemName: "checkmark.circle")
                            Text("Test Ask Hive Connection").font(HiveTheme.bodyFont(.medium))
                            Spacer()
                        }.padding(.horizontal, 12).padding(.vertical, 9)
                            .background(HiveTheme.bg, in: RoundedRectangle(cornerRadius: 10))
                            .foregroundStyle(HiveTheme.fg)
                    }
                    if !testStatus.isEmpty {
                        Text(testStatus).font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.accent)
                    }
                    ShortcutsLink()
                        .shortcutsLinkStyle(.dark)
                        .frame(maxWidth: .infinity)
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))

                if LocalSpeechModel.shared.status == "supported" || LocalSpeechModel.shared.status == "downloading" {
                    let busy = LocalSpeechModel.shared.status == "downloading"
                    Button(action: onDownloadModel) {
                        HStack {
                            Image(systemName: "arrow.down.circle")
                            Text(busy ? "Downloading Local Speech Model…" : "Download Local Transcription Model").font(HiveTheme.bodyFont(.medium))
                            Spacer()
                        }.padding(13).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 12))
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(HiveTheme.line)).foregroundStyle(HiveTheme.fg)
                    }.disabled(busy)
                }

                VStack(alignment: .leading, spacing: 8) {
                    Button { showBackground.toggle() } label: {
                        HStack { Text("In-app continuous listening (optional)").font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted); Spacer(); Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(HiveTheme.muted).rotationEffect(.degrees(showBackground ? 180 : 0)) }
                    }.buttonStyle(.plain)
                    if showBackground {
                        Toggle(isOn: Binding(get: { wake.active }, set: { v in onToggleContinuous(v) })) {
#if HIVE_APPSTORE
                            Text("Listen for “hive <command>” while Hive is open").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
#else
                            Text("Listen for “hive <command>” while open/minimized").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
#endif
                        }.tint(HiveTheme.accent)
                        if !wake.lastHeard.isEmpty { Text("Last heard: “\(wake.lastHeard)”").font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.muted) }
                        if !wake.lastError.isEmpty { Text(wake.lastError).font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.alert) }
                    }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}

#if HIVE_APPSTORE
struct AppStoreEditionSheet: View {
    let onOpenSafariSettings: () -> Void
    let onOpenVoiceMenu: () -> Void
    let onDismiss: () -> Void
    @State private var showPowerUser = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text("Hive App Store Edition").font(HiveTheme.titleFont()).foregroundStyle(HiveTheme.fg)
                    Spacer()
                    Button("Done", action: onDismiss).font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted)
                }

                VStack(alignment: .leading, spacing: 10) {
                    Text("Included out of the box").font(HiveTheme.bodyFont(.semibold)).foregroundStyle(HiveTheme.accent)
                    Text("Connect directly to your Hive Server over HTTPS via Cloudflare Edge or your local network with zero Developer Mode and zero VPN profiles.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)

                    Button(action: onOpenSafariSettings) {
                        HStack {
                            Image(systemName: "puzzlepiece.extension")
                            Text("Enable Safari Extension").font(HiveTheme.subheadFont())
                            Spacer()
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold))
                        }.padding(.horizontal, 14).padding(.vertical, 12)
                            .background(HiveTheme.accent, in: Capsule()).foregroundStyle(HiveTheme.onAccent)
                    }

                    Button(action: onOpenVoiceMenu) {
                        HStack {
                            Image(systemName: "waveform.badge.mic")
                            Text("Set Up Vocal Shortcuts & Siri").font(HiveTheme.bodyFont(.medium))
                            Spacer()
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(HiveTheme.muted)
                        }.padding(.horizontal, 14).padding(.vertical, 11)
                            .background(HiveTheme.bg, in: RoundedRectangle(cornerRadius: 12))
                            .foregroundStyle(HiveTheme.fg)
                    }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))

                VStack(alignment: .leading, spacing: 8) {
                    Button { showPowerUser.toggle() } label: {
                        HStack { Text("Optional power-user device automation").font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted); Spacer(); Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(HiveTheme.muted).rotationEffect(.degrees(showPowerUser ? 180 : 0)) }
                    }.buttonStyle(.plain)
                    if showPowerUser {
                        Text("Standard App Store apps cannot automate touches inside other iOS apps. If you need full cross-app iPhone screen control, build or self-sign the open-source power-user companion from the Hive GitHub repository (github.com/agenticaiuw/hive) with SideStore or Xcode.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}
#endif
