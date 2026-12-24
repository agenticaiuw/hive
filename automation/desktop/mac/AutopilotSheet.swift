import SwiftUI

struct AutopilotOverlayContent: View {
    @ObservedObject var s: IdeStore
    @State private var host = ""
    @State private var teamId = ""
    @State private var santaOn = false
    @State private var autoAllowGen = true
    @State private var forceExt = true
    @State private var extId = "ready"
    @State private var deviceCount = 0
    @State private var rootdOn = false
    @State private var lanUrl = ""
    @State private var saving = false

    private func tierRow(_ title: String, _ badge: String, _ good: Bool, _ lines: [String], _ note: String = "") -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 8) {
                Text(title).font(inter(13.5, .semibold)).foregroundStyle(Ink.text)
                Tag(text: badge, color: good ? Ink.good : Ink.honey, fill: good ? Ink.goodBg : Ink.honeyBg)
            }
            ForEach(lines, id: \.self) { line in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("•").foregroundStyle(Ink.honey)
                    Text(line).font(inter(12.5)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            if !note.isEmpty { Text(note).font(inter(11.5)).foregroundStyle(Ink.faint).fixedSize(horizontal: false, vertical: true) }
        }.padding(.horizontal, 14).padding(.vertical, 11)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                SectionLabel(text: "Supervision & Autopilot Benefits").padding(.leading, -6)
                Card {
                    tierRow("Standard Hive (Default)", "Zero Wipe", true, ["Drag Hive.app to Applications and open. Zero MDM or profiles required."])
                    Hair()
                    tierRow("Mac Autopilot (1 Double-Click)", "Zero Wipe", true, [
                        "Permanent Full Disk Access, Accessibility, Calendar, Reminders & curated AppleEvents across every update",
                        "Eliminates macOS 15+ monthly Screen Recording popups and auto-installs Chrome/Brave/Edge/Safari extensions",
                        "Optional root helper (app.hive.rootd) & North Pole Santa kernel guardrails",
                    ], "One-time Screen Recording/Mic consent & SecurityAgent Secure Event Input remain Apple-enforced.")
                    Hair()
                    tierRow("Supervised iPhone / iPad (Optional)", "1-Time Backup & Restore", false, [
                        "Zero-paste HTTPS auto-pairing (via Managed App Config), silent loopback VPN, Safari DDM AlwaysOn, live app discovery & remote wake",
                        "Silent MDM app updates require Ad Hoc/Enterprise or App Store/TestFlight signing; Apple Development builds update via in-app 1-tap OTA.",
                    ], "Optional power tier via Apple Configurator. Free Apple IDs stay on SideStore; closed-app wake word uses Vocal Shortcuts.")
                }
                SectionLabel(text: "Built-In Server MDM Config (Optional)").padding(.leading, -6)
                Card {
                    VStack(alignment: .leading, spacing: 10) {
                        Text("Apple allows one MDM server per device. If your iPhone/Mac is already managed by an external MDM add-on, manage it there instead of enrolling here.")
                            .font(inter(12))
                            .foregroundStyle(Ink.faint)
                            .fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            Field(prompt: "Server hostname (e.g. hive.yourdomain.com)", text: $host)
                            Field(prompt: "Apple Developer Team ID (optional)", text: $teamId).frame(width: 240)
                        }
                        HStack(spacing: 16) {
                            Toggle("Santa Guardrails (FAA + CEL)", isOn: $santaOn).toggleStyle(.checkbox).font(inter(12.5))
                            Toggle("Auto-allow generated Mac apps", isOn: $autoAllowGen).toggleStyle(.checkbox).font(inter(12.5))
                            Toggle("Force Chrome/Brave/Edge CRX3", isOn: $forceExt).toggleStyle(.checkbox).font(inter(12.5))
                        }
                        HStack(spacing: 8) {
                            Button(saving ? "Saving…" : "Save Config") {
                                saving = true
                                Task {
                                    _ = await s.saveAutopilotConfig(["enabled": true, "server_host": host, "team_id": teamId, "santa_enabled": santaOn, "santa_auto_allow_generated": autoAllowGen, "browser_forcelist": forceExt])
                                    saving = false
                                }
                            }.buttonStyle(Pill(primary: true)).disabled(saving)
                            Button("Install Mac Profile") { s.downloadAutopilotProfile("macos.mobileconfig", filename: "Hive-Autopilot-macOS.mobileconfig", openAfter: true) }.buttonStyle(Pill())
                            Button("iOS Profile") { s.downloadAutopilotProfile("ios.mobileconfig", filename: "Hive-Autopilot-iOS.mobileconfig") }.buttonStyle(Pill())
                            Button("Windows Policy") { s.downloadAutopilotProfile("windows.ps1", filename: "Hive-Browser-Extension-Policy.ps1") }.buttonStyle(Pill())
                        }
                    }.padding(14)
                    Hair()
                    HStack(spacing: 14) {
                        Text("Devices: \(deviceCount)").font(inter(12)).foregroundStyle(Ink.muted)
                        Text("CRX3: \(extId)").font(mono(11.5)).foregroundStyle(Ink.muted)
                        Text("Root Helper: \(rootdOn ? "Active" : "Optional")").font(inter(12)).foregroundStyle(Ink.muted)
                        Spacer()
                        if !lanUrl.isEmpty { Text("LAN Direct: \(lanUrl)").font(mono(11.5)).foregroundStyle(Ink.good).textSelection(.enabled) }
                    }.padding(.horizontal, 14).padding(.vertical, 10)
                }
            }.padding(18)
        }.task {
            let (st, lan) = await s.loadAutopilotStatus()
            if let cfg = st?["config"] as? [String: Any] {
                host = cfg["server_host"] as? String ?? ""
                teamId = cfg["team_id"] as? String ?? ""
                santaOn = cfg["santa_enabled"] as? Bool ?? false
                autoAllowGen = cfg["santa_auto_allow_generated"] as? Bool ?? true
                forceExt = cfg["browser_forcelist"] as? Bool ?? true
            }
            if let crx = st?["crx"] as? [String: Any], let id = crx["ext_id"] as? String { extId = id }
            deviceCount = (st?["devices"] as? [[String: Any]])?.count ?? 0
            rootdOn = st?["rootd_installed"] as? Bool ?? false
            lanUrl = (lan?["direct_urls"] as? [String])?.first ?? ""
        }
    }
}
