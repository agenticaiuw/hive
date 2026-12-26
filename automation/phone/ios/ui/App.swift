// HiveApp framework: Dashboard UI, Cloudflare Edge HTTPS/WSS Link, upgrade-resilient pairing, and migration.
import AppIntents
import AudioToolbox
import AVFoundation
import CoreText
import Foundation
import Network
import Security
import Speech
import SwiftUI
import UIKit
import UserNotifications
import WebKit

private enum HiveTheme {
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

@objc(HiveDashboard) public final class Dashboard: UIViewController, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
#if !HIVE_APPSTORE
    private(set) static var window: UIWindow?
    static var taps = 0

    @objc public static func show() {
        attach()
        for n in [UIScene.willConnectNotification, UIScene.willEnterForegroundNotification, UIScene.didActivateNotification, UIApplication.didBecomeActiveNotification] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { _ in attach() }
        }
    }

    static var scene: UIWindowScene? {
        let ss = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return ss.first { $0.activationState == .foregroundActive } ?? ss.first { $0.activationState == .foregroundInactive } ?? ss.first
    }

    private static func attach() {
        let s = scene
        let w = window ?? {
            let w = s.map { UIWindow(windowScene: $0) } ?? UIWindow(frame: UIScreen.main.bounds)
            w.rootViewController = Dashboard(); w.windowLevel = .normal + 1; w.overrideUserInterfaceStyle = .dark; return w
        }()
        if let s, w.windowScene !== s { w.windowScene = s }
        w.isHidden = false; w.makeKeyAndVisible(); window = w
    }

    private static var dashboard: Dashboard? { (window?.rootViewController as? Dashboard).flatMap { $0.isViewLoaded ? $0 : nil } }
    static var reloadFrame: CGRect { dashboard.map { $0.voice.convert($0.voice.bounds, to: nil) } ?? .zero }
    static var webFrame: CGRect { dashboard.map { $0.web.convert($0.web.bounds, to: nil) } ?? .zero }
    static var page: String { dashboard?.page ?? "no window" }

    static func preview() {
        guard let d = dashboard, Link.shared.pairing == nil else { return }
        d.previewing = true; d.pairOverlay.isHidden = true
        d.page = "loading the probe's page"
        d.web.loadHTMLString("<meta name=viewport content='width=device-width'><style>:root{color-scheme:dark;font-family:system-ui;background:#0d0f13;color:#f3f4f6}</style><h1>Hive</h1><p>The probe's page, in Hive's web view.</p>", baseURL: nil)
    }
#endif

    private let status = UILabel(), actions = UIStackView()
    private let retryBtn = UIButton(type: .system), safari = UIButton(type: .system), voice = UIButton(type: .system)
    private let pairOverlay = UIView(), pairCard = UIView(), pairTitle = UILabel(), pairSub = UILabel(), pairStatus = UILabel()
    private let scanBtn = UIButton(type: .system), pasteBtn = UIButton(type: .system)
#if !HIVE_APPSTORE
    private let control = UILabel(), card = UIView(), install = UIButton(type: .system), phoneBtn = UIButton(type: .system)
    private let controlRow = UIStackView(), enableControlBtn = UIButton(type: .system), dismissControlBtn = UIButton(type: .system)
    private var previewing = false
#else
    private let editionBtn = UIButton(type: .system)
#endif
    private var loadFailed = false, retryWork: DispatchWorkItem?, lastOnline = false
    private lazy var web: WKWebView = {
        let cfg = WKWebViewConfiguration()
        cfg.allowsInlineMediaPlayback = true
        cfg.mediaTypesRequiringUserActionForPlayback = []
        cfg.userContentController.add(self, name: "hiveVoice")
        cfg.userContentController.add(self, name: "hiveApp")
        return WKWebView(frame: .zero, configuration: cfg)
    }()
    private var shown: URL?, page = "nothing yet"

    // Hive's obsidian + crisp blue palette, Inter throughout. Dark only.
    private static let bg = HiveTheme.ui(HiveTheme.bgHex), surface = HiveTheme.ui(HiveTheme.surfaceHex), line = HiveTheme.ui(HiveTheme.lineHex)
    private static let strong = HiveTheme.ui(HiveTheme.strongHex), text = HiveTheme.ui(HiveTheme.fgHex), muted = HiveTheme.ui(HiveTheme.mutedHex), faint = HiveTheme.ui(HiveTheme.faintHex)
    private static let accent = HiveTheme.ui(HiveTheme.accentHex), onAccent = HiveTheme.ui(HiveTheme.onAccentHex), alert = HiveTheme.ui(HiveTheme.alertHex)
    private static let inter: Bool = {
        let files = FileManager.default.enumerator(at: Bundle.main.bundleURL, includingPropertiesForKeys: nil)
        while let f = files?.nextObject() as? URL {
            let ext = f.pathExtension.lowercased()
            if (ext == "ttf" || ext == "otf") && f.lastPathComponent.lowercased().hasPrefix("inter") {
                CTFontManagerRegisterFontsForURL(f as CFURL, .process, nil)
            }
        }
        return !UIFont.fontNames(forFamilyName: "Inter").isEmpty
    }()
    private static func font(_ size: CGFloat, _ weight: UIFont.Weight = .regular) -> UIFont {
        guard inter else { return .systemFont(ofSize: size, weight: weight) }
        let ps = weight == .bold ? "Inter-Bold" : (weight == .semibold ? "Inter-SemiBold" : (weight == .medium ? "Inter-Medium" : "Inter-Regular"))
        return UIFont(name: ps, size: size) ?? UIFont(descriptor: UIFontDescriptor(fontAttributes: [.family: "Inter", .traits: [UIFontDescriptor.TraitKey.weight: weight]]), size: size)
    }
    static func card(_ v: UIView, _ content: UIView, radius: CGFloat = 16, padV: CGFloat = 12, padH: CGFloat = 14) {
        v.backgroundColor = surface; v.layer.cornerRadius = radius; v.layer.borderWidth = 1; v.layer.borderColor = line.cgColor
        content.translatesAutoresizingMaskIntoConstraints = false; v.addSubview(content)
        NSLayoutConstraint.activate([content.topAnchor.constraint(equalTo: v.topAnchor, constant: padV), content.bottomAnchor.constraint(equalTo: v.bottomAnchor, constant: -padV),
            content.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: padH), content.trailingAnchor.constraint(equalTo: v.trailingAnchor, constant: -padH)])
    }
    static func label(_ l: UILabel, _ size: CGFloat, _ weight: UIFont.Weight = .regular, _ color: UIColor, center: Bool = false, lines: Int = 2) {
        l.font = font(size, weight); l.textColor = color; l.numberOfLines = lines; if center { l.textAlignment = .center }
    }
    static func pill(_ b: UIButton, _ title: String, primary: Bool, symbol: String? = nil, heightInset: CGFloat = 9) {
        var c = primary ? UIButton.Configuration.filled() : UIButton.Configuration.bordered()
        c.title = title; c.cornerStyle = .capsule; c.imagePadding = 8; c.contentInsets = NSDirectionalEdgeInsets(top: heightInset, leading: 18, bottom: heightInset, trailing: 18)
        if let symbol { c.image = UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold)) }
        c.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { var a = $0; a.font = font(15, .semibold); return a }
        c.baseBackgroundColor = primary ? accent : surface; c.baseForegroundColor = primary ? onAccent : text
        if !primary { c.background.strokeColor = strong; c.background.strokeWidth = 1 }
        b.configuration = c
    }

    public override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    // The dashboard fills the screen. Above it sits one quiet line: connection status, Voice, and Safari Extension.
    // Updates auto-sync continuously and auto-retry on errors, so no manual reload icon clutters the bar.
    public override func viewDidLoad() {
        super.viewDidLoad()
        overrideUserInterfaceStyle = .dark; view.backgroundColor = Dashboard.bg
        status.numberOfLines = 1; status.lineBreakMode = .byTruncatingTail; status.font = Dashboard.font(13.5)
        Dashboard.pill(retryBtn, "Retry", primary: false)
        retryBtn.addAction(UIAction { [weak self] _ in guard let self else { return }; self.loadFailed = false; self.shown = nil; Link.shared.retryNow(); self.refresh() }, for: .touchUpInside)
        var r = UIButton.Configuration.plain()
        r.baseForegroundColor = Dashboard.muted; r.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 12, bottom: 10, trailing: 0)
        r.image = UIImage(systemName: "puzzlepiece.extension", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        safari.configuration = r; safari.accessibilityLabel = "Safari Extension"
        safari.addAction(UIAction { [weak self] _ in self?.showSafariExtension() }, for: .touchUpInside)
        r.image = UIImage(systemName: "mic", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        voice.configuration = r; voice.accessibilityLabel = "Voice & Wake Word"
        voice.addAction(UIAction { [weak self] _ in
#if !HIVE_APPSTORE
            Dashboard.taps += 1
#endif
            self?.showVoiceMenu()
        }, for: .touchUpInside)

        let qrGlyph = UIImageView(image: UIImage(systemName: "qrcode.viewfinder", withConfiguration: UIImage.SymbolConfiguration(pointSize: 28, weight: .medium)))
        qrGlyph.tintColor = Dashboard.accent; qrGlyph.contentMode = .scaleAspectFit
        Dashboard.label(pairTitle, 19, .semibold, Dashboard.text, center: true, lines: 1); Dashboard.label(pairSub, 13.5, .regular, Dashboard.muted, center: true); Dashboard.label(pairStatus, 12, .regular, Dashboard.alert, center: true); pairStatus.isHidden = true
        Dashboard.pill(scanBtn, "Scan QR Code", primary: true, symbol: "qrcode.viewfinder", heightInset: 13); scanBtn.addAction(UIAction { [weak self] _ in self?.presentQRScanner() }, for: .touchUpInside)
        Dashboard.pill(pasteBtn, "Paste Link", primary: false, symbol: "doc.on.clipboard", heightInset: 12); pasteBtn.addAction(UIAction { [weak self] _ in self?.pasteOrPromptLink() }, for: .touchUpInside)
        let pairBtns = UIStackView(arrangedSubviews: [scanBtn, pasteBtn]); pairBtns.axis = .vertical; pairBtns.spacing = 10
        let pairStack = UIStackView(arrangedSubviews: [qrGlyph, pairTitle, pairSub, pairStatus, pairBtns])
        pairStack.axis = .vertical; pairStack.spacing = 10; pairStack.setCustomSpacing(20, after: pairSub); pairStack.setCustomSpacing(16, after: pairStatus)
        Dashboard.card(pairCard, pairStack, radius: 20, padV: 26, padH: 22); pairCard.translatesAutoresizingMaskIntoConstraints = false
        pairOverlay.backgroundColor = Dashboard.bg; pairOverlay.translatesAutoresizingMaskIntoConstraints = false; pairOverlay.addSubview(pairCard)
        let cardW = pairCard.widthAnchor.constraint(equalTo: pairOverlay.widthAnchor, constant: -48); cardW.priority = .defaultHigh
        NSLayoutConstraint.activate([pairCard.centerXAnchor.constraint(equalTo: pairOverlay.centerXAnchor), pairCard.centerYAnchor.constraint(equalTo: pairOverlay.centerYAnchor, constant: -20), pairCard.widthAnchor.constraint(lessThanOrEqualToConstant: 340), cardW])
#if !HIVE_APPSTORE
        r.image = UIImage(systemName: "iphone.radiowaves.left.and.right", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        phoneBtn.configuration = r; phoneBtn.accessibilityLabel = "Phone Control"
        phoneBtn.addAction(UIAction { [weak self] _ in self?.showPhoneControlSheet() }, for: .touchUpInside)
        Dashboard.pill(install, "Update Hive", primary: false); install.addAction(UIAction { [weak self] _ in self?.updateHive() }, for: .touchUpInside)
        for b in [install, retryBtn, safari, voice, phoneBtn] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let top = UIStackView(arrangedSubviews: [status, phoneBtn, voice, safari]); top.alignment = .center; top.spacing = 8
        for v in [retryBtn, install, UIView()] { actions.addArrangedSubview(v) }; actions.spacing = 8
        control.numberOfLines = 0; control.font = Dashboard.font(13.5); control.textColor = Dashboard.text
        Dashboard.pill(enableControlBtn, "Enable", primary: true, heightInset: 7); enableControlBtn.addAction(UIAction { _ in Link.shared.requestPhoneControl() }, for: .touchUpInside)
        Dashboard.pill(dismissControlBtn, "Not Now", primary: false, heightInset: 7); dismissControlBtn.addAction(UIAction { _ in Link.shared.dismissPhoneControlPrompt() }, for: .touchUpInside)
        for v in [enableControlBtn, dismissControlBtn, UIView()] { controlRow.addArrangedSubview(v) }; controlRow.spacing = 8; controlRow.isHidden = true
        let controlStack = UIStackView(arrangedSubviews: [control, controlRow]); controlStack.axis = .vertical; controlStack.spacing = 10
        Dashboard.card(card, controlStack)
        let bar = UIStackView(arrangedSubviews: [top, actions, card]); bar.axis = .vertical; bar.spacing = 8
#else
        r.image = UIImage(systemName: "info.circle", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        editionBtn.configuration = r; editionBtn.accessibilityLabel = "App Store Edition"; editionBtn.addAction(UIAction { [weak self] _ in self?.showEditionSheet() }, for: .touchUpInside)
        for b in [retryBtn, safari, voice, editionBtn] { b.setContentHuggingPriority(.required, for: .horizontal); b.setContentCompressionResistancePriority(.required, for: .horizontal) }
        let top = UIStackView(arrangedSubviews: [status, voice, safari, editionBtn]); top.alignment = .center; top.spacing = 8
        for v in [retryBtn, UIView()] { actions.addArrangedSubview(v) }; actions.spacing = 8
        let bar = UIStackView(arrangedSubviews: [top, actions]); bar.axis = .vertical; bar.spacing = 8
#endif
        status.isUserInteractionEnabled = true
        status.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(onTapStatus)))
        web.navigationDelegate = self; web.uiDelegate = self; web.isOpaque = false; web.backgroundColor = .clear; web.scrollView.backgroundColor = .clear
        web.scrollView.alwaysBounceHorizontal = false; web.scrollView.showsHorizontalScrollIndicator = false
        for v in [bar, web, pairOverlay] { v.translatesAutoresizingMaskIntoConstraints = false; view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: g.topAnchor), bar.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 16), bar.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            web.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 4), web.leadingAnchor.constraint(equalTo: view.leadingAnchor), web.trailingAnchor.constraint(equalTo: view.trailingAnchor), web.bottomAnchor.constraint(equalTo: g.bottomAnchor),
            pairOverlay.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 4), pairOverlay.leadingAnchor.constraint(equalTo: view.leadingAnchor), pairOverlay.trailingAnchor.constraint(equalTo: view.trailingAnchor), pairOverlay.bottomAnchor.constraint(equalTo: g.bottomAnchor),
        ])
        NotificationCenter.default.addObserver(forName: Link.changed, object: nil, queue: .main) { [weak self] _ in self?.refresh() }
        refresh()
    }

    @objc private func onTapStatus() { promptConnect() }

    private func clipboardTicket() -> String? {
        guard UIPasteboard.general.hasStrings,
              let clip = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines),
              let t = Pairing.parseTicket(clip), Pairing.isUsableURL(t.url) else { return nil }
        if !t.code.isEmpty || Link.shared.hasPreservedToken { return clip }
        return nil
    }

    private func presentQRScanner() {
        guard presentedViewController == nil else { return }
        let scanner = QrScannerViewController(
            onScanned: { [weak self] t in self?.dismiss(animated: true) { Link.shared.pair(ticket: t) } },
            onPasteFallback: { [weak self] in self?.dismiss(animated: true) { self?.pasteOrPromptLink() } }
        )
        scanner.modalPresentationStyle = .fullScreen; present(scanner, animated: true)
    }

    private func pasteOrPromptLink() { if let clip = clipboardTicket() { Link.shared.pair(ticket: clip) } else { promptConnect() } }

    private func promptConnect() {
        guard presentedViewController == nil else { return }
        let title = Link.shared.needsReconnect ? "Reconnect to Hive" : "Pair with Hive"
        let a = UIAlertController(title: title, message: "Paste your pairing link.", preferredStyle: .alert)
        a.addTextField { tf in
            tf.placeholder = "https://…#code"
            tf.autocorrectionType = .no; tf.autocapitalizationType = .none; tf.keyboardType = .URL
            if let clip = self.clipboardTicket() { tf.text = clip }
            else if let edge = Pairing.loadLastEdgeURL() { tf.text = edge }
        }
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        if Link.shared.pairing != nil {
            a.addAction(UIAlertAction(title: "Disconnect", style: .destructive) { _ in Link.shared.disconnect() })
        }
        a.addAction(UIAlertAction(title: "Connect", style: .default) { _ in
            let raw = a.textFields?.first?.text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !raw.isEmpty { Link.shared.pair(ticket: raw) }
        })
        present(a, animated: true)
    }

    private func presentSheet<V: View>(_ sheet: V) {
        guard presentedViewController == nil else { return }
        let host = UIHostingController(rootView: sheet); host.overrideUserInterfaceStyle = .dark; host.view.backgroundColor = Dashboard.bg
        if let sp = host.sheetPresentationController { sp.detents = [.medium(), .large()]; sp.prefersGrabberVisible = true; sp.preferredCornerRadius = 22 }
        present(host, animated: true)
    }

    private func openURLChain(_ candidates: [String]) {
        guard let first = candidates.first else { return }
        guard let u = URL(string: first) else { openURLChain(Array(candidates.dropFirst())); return }
        UIApplication.shared.open(u, options: [:]) { [weak self] ok in if !ok { self?.openURLChain(Array(candidates.dropFirst())) } }
    }

#if !HIVE_APPSTORE
    private func updateHive(reinstall: Bool = false) {
        if let url = Link.shared.update ?? (reinstall ? Link.shared.latestInstallURL : nil) { openInstaller(url); return }
        Link.shared.checkPublishedUpdate { [weak self] fresh in
            guard let self else { return }
            if let u = fresh { self.openInstaller(u) } else { self.showNotice("Can’t check for updates", "No published install link is reachable right now — check your connection and try again.") }
        }
    }

    private func openInstaller(_ url: URL) {
        install.isEnabled = false; install.configuration?.title = "Installing…"; install.configuration?.showsActivityIndicator = true
        UIApplication.shared.open(url, options: [:]) { [weak self] ok in
            guard let self else { return }
            if !ok {
                self.install.isEnabled = true; self.install.configuration?.title = "Update Hive"; self.install.configuration?.showsActivityIndicator = false
                self.showNotice("Couldn't open the installer", "iOS couldn't open the Hive install link.")
                return
            }
            // Don't stack an overlapping UIAlertController over iOS's native "would like to install Hive" system sheet.
            DispatchQueue.main.asyncAfter(deadline: .now() + 8) { [weak self] in
                guard let self else { return }
                self.install.isEnabled = true; self.install.configuration?.title = "Update Hive"; self.install.configuration?.showsActivityIndicator = false
            }
        }
    }

    private func showPhoneControlSheet() {
        presentSheet(PhoneControlSheet(onStart: { [weak self] in
            self?.dismiss(animated: true) { Link.shared.requestPhoneControl() }
        }, onDismiss: { [weak self] in self?.dismiss(animated: true) }))
    }
#else
    private func showEditionSheet() {
        presentSheet(AppStoreEditionSheet(
            onOpenSafariSettings: { [weak self] in self?.dismiss(animated: true) { self?.showSafariExtension() } },
            onOpenVoiceMenu: { [weak self] in self?.dismiss(animated: true) { self?.showVoiceMenu() } },
            onDismiss: { [weak self] in self?.dismiss(animated: true) }
        ))
    }
#endif

    // The extension ships inside this app; iOS only lets people switch it on in Settings → Apps → Safari → Extensions.
    private func showSafariExtension() {
        guard presentedViewController == nil else { return }
        let bundled = Bundle.main.builtInPlugInsURL.map { FileManager.default.fileExists(atPath: $0.appendingPathComponent("HiveSafari.appex").path) } ?? false
        if !bundled { showNotice("Safari Extension Not Bundled", "This install doesn’t include the Safari extension component. Reinstall Hive with Safari extensions enabled, then turn on Hive in Settings → Apps → Safari → Extensions."); return }
        let a = UIAlertController(title: "Safari Extension", message: "Enable Hive in Settings → Apps → Safari → Extensions → Hive.\n\nNote: Safari extensions do NOT appear inside Hive’s own app settings page — if Settings opens to Hive, tap Back (< Apps) → Safari → Extensions → Hive.", preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "Not Now", style: .cancel))
        a.addAction(UIAlertAction(title: "Open Settings", style: .default) { [weak self] _ in
#if !HIVE_APPSTORE
            self?.openURLChain(["App-Prefs:SAFARI&path=WEB_EXTENSIONS", UIApplication.openSettingsURLString])
#else
            self?.openURLChain([UIApplication.openSettingsURLString])
#endif
        })
        present(a, animated: true)
    }

    private func openVocalShortcutsSettings() {
#if !HIVE_APPSTORE
        openURLChain(["App-Prefs:ACCESSIBILITY&path=VOCAL_SHORTCUTS", "App-Prefs:ACCESSIBILITY", UIApplication.openSettingsURLString])
#else
        openURLChain([UIApplication.openSettingsURLString])
#endif
    }

    private func showVoiceMenu() {
        presentSheet(VoiceWakeWordSheet(
            onOpenVocalShortcuts: { [weak self] in self?.dismiss(animated: true) { self?.openVocalShortcutsSettings() } },
            onDownloadModel: { [weak self] in self?.triggerLocalVoiceDownload() },
            onToggleContinuous: { [weak self] enable in WakeWordListener.shared.setEnabled(enable) { err in if let err { self?.showNotice("Voice permission", err) }; self?.refresh() } },
            onDismiss: { [weak self] in self?.dismiss(animated: true) }
        ))
    }

    private func pushNativeVoiceState() { web.evaluateJavaScript("window.__hiveSetNativeVoice?.(\(LocalSpeechModel.shared.jsPayload()))", completionHandler: nil) }

    private func pushIOSAppInfo() {
        let ver = (Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String) ?? "1.0"
        let bld = (Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String) ?? "dev"
#if HIVE_APPSTORE
        let obj: [String: Any] = ["version": ver, "build": bld, "edition": "appstore", "updateAvailable": false, "hasInstallURL": false]
#else
        let obj: [String: Any] = ["version": ver, "build": bld, "edition": "poweruser", "updateAvailable": Link.shared.update != nil, "hasInstallURL": (Link.shared.update ?? Link.shared.latestInstallURL) != nil]
#endif
        guard let json = safeJSONString(obj) else { return }
        web.evaluateJavaScript("window.__hiveSetIOSApp?.(\(json))", completionHandler: nil)
    }

    private func triggerLocalVoiceDownload() {
        Task { @MainActor [weak self] in
            await LocalSpeechModel.shared.download { [weak self] in self?.pushNativeVoiceState() }
            self?.pushNativeVoiceState()
            if !LocalSpeechModel.shared.lastError.isEmpty {
                self?.showNotice("Transcription model", LocalSpeechModel.shared.lastError)
            }
        }
    }

    public func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let action = body["action"] as? String else { return }
        if message.name == "hiveApp" {
#if !HIVE_APPSTORE
            if action == "reinstall" || action == "update" || action == "install" { updateHive(reinstall: true) }
            else if action == "status" { pushIOSAppInfo() }
#else
            if action == "status" { pushIOSAppInfo() }
#endif
            if action == "edge_url" || action == "moved_to" {
                let moved = body["moved_to"] as? String
                let edge = (body["edge_url"] as? String) ?? (body["url"] as? String)
                Link.shared.applyCanonicalURLHint(movedTo: moved, edgeURL: edge)
            } else if action == "reconnect" {
                promptConnect()
            }
            return
        }
        guard message.name == "hiveVoice" else { return }
        if action == "status" {
            Task { @MainActor in
                await LocalSpeechModel.shared.refresh()
                self.pushNativeVoiceState()
            }
        } else if action == "download" {
            triggerLocalVoiceDownload()
        }
    }

    private func showNotice(_ title: String, _ message: String) {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: title, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default)); present(a, animated: true)
    }

    private func refresh() {
        let link = Link.shared
        let showPairUI = !link.connected && (link.pairing == nil || link.needsReconnect)
#if !HIVE_APPSTORE
        let hidePairOverlay = !showPairUI || previewing
#else
        let hidePairOverlay = !showPairUI
#endif
        pairOverlay.isHidden = hidePairOverlay
        if !hidePairOverlay {
            pairTitle.text = link.reconnectTitle
            pairSub.text = link.reconnectGuidance
            let showNote = !link.pairNote.isEmpty && !link.isSilentMigrationNote
            pairStatus.isHidden = !showNote
            pairStatus.text = showNote ? link.pairNote : nil
            pairStatus.textColor = link.pairingInProgress ? Dashboard.accent : Dashboard.alert
            scanBtn.isEnabled = !link.pairingInProgress
            pasteBtn.isEnabled = !link.pairingInProgress
        }
        let friendlyLabel: String = {
            if !hidePairOverlay { return "" }
            guard link.connected else { return link.summary }
            let raw = link.pairing?.label ?? ""
            return raw.isEmpty ? "Hive" : raw
        }()
        status.text = friendlyLabel; status.textColor = link.connected ? Dashboard.faint : (link.refused ? Dashboard.alert : Dashboard.muted)
        let listening = WakeWordListener.shared.active
        voice.configuration?.image = UIImage(systemName: listening ? "mic.fill" : "mic", withConfiguration: UIImage.SymbolConfiguration(pointSize: 15, weight: .semibold))
        voice.configuration?.baseForegroundColor = listening ? Dashboard.accent : Dashboard.muted
        retryBtn.isHidden = !loadFailed || !hidePairOverlay
#if !HIVE_APPSTORE
        install.isHidden = link.update == nil; actions.isHidden = retryBtn.isHidden && install.isHidden
        let pcActive = link.calls != nil, pcStarting = link.phoneControlRequested && !pcActive
        let pcOffline = pcActive && !link.wsConnected
        phoneBtn.configuration?.baseForegroundColor = pcActive ? (pcOffline ? Dashboard.alert : Dashboard.accent) : (pcStarting ? Dashboard.text : Dashboard.muted)
        control.text = pcOffline ? (link.wsRefused ? "Phone control key expired — tap Retry or pair again." : "Phone control offline — reconnecting…") : link.control
        controlRow.isHidden = !link.phoneControlPrompted || pcActive
        card.isHidden = (pcActive && !pcOffline) || (!pcOffline && link.control.isEmpty && !link.phoneControlPrompted)
        if pcOffline { retryBtn.isHidden = false; actions.isHidden = false }
#else
        actions.isHidden = retryBtn.isHidden
#endif
        pushIOSAppInfo()
        let becameOnline = link.connected && !lastOnline
        lastOnline = link.connected
        guard let p = link.pairing, let dash = link.dashboardURL else { return }
        if shown != dash || (becameOnline && loadFailed) {
            shown = dash; loadFailed = false; retryBtn.isHidden = true; page = "loading \(p.label)"
            web.load(URLRequest(url: dash, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 30))
        }
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        loadFailed = false; retryWork?.cancel(); retryWork = nil; retryBtn.isHidden = true
#if !HIVE_APPSTORE
        actions.isHidden = retryBtn.isHidden && install.isHidden
#else
        actions.isHidden = retryBtn.isHidden
#endif
        page = "loaded \(webView.url?.host ?? "the probe's page")"
        pushIOSAppInfo()
        Task { @MainActor in
            await LocalSpeechModel.shared.refresh()
            self.pushNativeVoiceState()
        }
    }
    public func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType, decisionHandler: @escaping (WKPermissionDecision) -> Void) {
        let host = origin.host.lowercased()
        decisionHandler((host == "127.0.0.1" || host == "localhost" || host == "::1" || host == Link.shared.activeBase?.host?.lowercased()) ? .grant : .prompt)
    }
    public func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping () -> Void) {
        let a = UIAlertController(title: "Hive", message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(a, animated: true)
    }
    public func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping (Bool) -> Void) {
        let a = UIAlertController(title: "Hive", message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        a.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(true) })
        present(a, animated: true)
    }
    public func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
#if !HIVE_APPSTORE
        guard let url = action.request.url, url.scheme == "itms-services" else { decisionHandler(.allow); return }
        decisionHandler(.cancel)
        UIApplication.shared.open(url, options: [:]) { [weak self] ok in if !ok { self?.showNotice("Couldn't open the installer", "iOS couldn't open the Hive install link.") } }
#else
        decisionHandler(.allow)
#endif
    }
    public func webView(_ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse, decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
        if let http = navigationResponse.response as? HTTPURLResponse {
            Link.shared.observeHTTPResponse(http, data: nil)
            if http.statusCode == 410 {
                Link.shared.probeServerNow()
                decisionHandler(.cancel); return
            }
        }
        decisionHandler(.allow)
    }
    public func webView(_ w: WKWebView, didFail n: WKNavigation!, withError e: Error) { failed(e) }
    public func webView(_ w: WKWebView, didFailProvisionalNavigation n: WKNavigation!, withError e: Error) { failed(e) }
    private func failed(_ e: Error) {
        if (e as NSError).code == NSURLErrorCancelled { return }
        shown = nil; loadFailed = true; page = "failed: \(e.localizedDescription)"
        status.text = "Reconnecting…"; status.textColor = Dashboard.alert
        retryBtn.isHidden = !pairOverlay.isHidden; actions.isHidden = retryBtn.isHidden
        retryWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.loadFailed else { return }
            Link.shared.retryNow(); self.refresh()
        }
        retryWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 3.0, execute: work)
    }
}

private final class QrScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    private let onScanned: (String) -> Void, onPasteFallback: () -> Void
    private let session = AVCaptureSession(), queue = DispatchQueue(label: "app.hive.qr"), hint = UILabel(), fbCard = UIView(), fbMsg = UILabel(), settingsBtn = UIButton(type: .system)
    private var preview: AVCaptureVideoPreviewLayer?, configured = false, handled = false
    init(onScanned: @escaping (String) -> Void, onPasteFallback: @escaping () -> Void) { self.onScanned = onScanned; self.onPasteFallback = onPasteFallback; super.init(nibName: nil, bundle: nil) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }
    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }
    override func viewDidLoad() {
        super.viewDidLoad(); overrideUserInterfaceStyle = .dark; view.backgroundColor = HiveTheme.ui(HiveTheme.bgHex)
        let title = UILabel(); title.text = "Scan QR Code"; Dashboard.label(title, 19, .semibold, HiveTheme.ui(HiveTheme.fgHex), lines: 1)
        let close = UIButton(type: .system); Dashboard.pill(close, "Cancel", primary: false, heightInset: 7); close.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.dismiss(animated: true) }, for: .touchUpInside)
        let header = UIStackView(arrangedSubviews: [title, UIView(), close]); header.alignment = .center
        let box = UIView(); box.layer.cornerRadius = 20; box.layer.borderWidth = 2.5; box.layer.borderColor = HiveTheme.ui(HiveTheme.accentHex).cgColor; box.isUserInteractionEnabled = false
        hint.text = "Point at the QR code in Settings → Devices."; Dashboard.label(hint, 13.5, .medium, HiveTheme.ui(HiveTheme.fgHex), center: true)
        let pasteFooter = UIButton(type: .system); Dashboard.pill(pasteFooter, "Paste Link", primary: false, heightInset: 10); pasteFooter.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.onPasteFallback() }, for: .touchUpInside)
        let footer = UIStackView(arrangedSubviews: [hint, pasteFooter]); footer.axis = .vertical; footer.alignment = .center; footer.spacing = 14
        Dashboard.label(fbMsg, 13.5, .regular, HiveTheme.ui(HiveTheme.mutedHex), center: true, lines: 3)
        let fbPaste = UIButton(type: .system); Dashboard.pill(fbPaste, "Paste Link", primary: true, heightInset: 11); fbPaste.addAction(UIAction { [weak self] _ in self?.stopSession(); self?.onPasteFallback() }, for: .touchUpInside)
        var sc = UIButton.Configuration.plain(); sc.title = "Open Settings"; sc.baseForegroundColor = HiveTheme.ui(HiveTheme.accentHex); settingsBtn.configuration = sc
        settingsBtn.addAction(UIAction { _ in if let u = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(u) } }, for: .touchUpInside)
        let fbStack = UIStackView(arrangedSubviews: [fbMsg, fbPaste, settingsBtn]); fbStack.axis = .vertical; fbStack.alignment = .center; fbStack.spacing = 12
        Dashboard.card(fbCard, fbStack, radius: 18, padV: 22, padH: 20); fbCard.isHidden = true
        for v in [box, header, footer, fbCard] { v.translatesAutoresizingMaskIntoConstraints = false; view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([header.topAnchor.constraint(equalTo: g.topAnchor, constant: 12), header.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 20), header.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -20),
            box.centerXAnchor.constraint(equalTo: view.centerXAnchor), box.centerYAnchor.constraint(equalTo: view.centerYAnchor, constant: -20), box.widthAnchor.constraint(equalToConstant: 240), box.heightAnchor.constraint(equalToConstant: 240),
            footer.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 24), footer.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -24), footer.bottomAnchor.constraint(equalTo: g.bottomAnchor, constant: -28),
            fbCard.centerXAnchor.constraint(equalTo: view.centerXAnchor), fbCard.centerYAnchor.constraint(equalTo: view.centerYAnchor), fbCard.widthAnchor.constraint(lessThanOrEqualToConstant: 320), fbCard.leadingAnchor.constraint(greaterThanOrEqualTo: g.leadingAnchor, constant: 24)])
        let fail = { (m: String, cfg: Bool) in box.isHidden = true; footer.isHidden = true; self.fbMsg.text = m; self.settingsBtn.isHidden = !cfg; self.fbCard.isHidden = false }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: startSession(onFail: fail)
        case .notDetermined: AVCaptureDevice.requestAccess(for: .video) { [weak self] ok in DispatchQueue.main.async { ok ? self?.startSession(onFail: fail) : fail("Camera access is off. Enable it in Settings or paste your link.", true) } }
        default: fail("Camera access is off. Enable it in Settings or paste your link.", true)
        }
    }
    override func viewDidLayoutSubviews() { super.viewDidLayoutSubviews(); preview?.frame = view.bounds }
    override func viewWillDisappear(_ animated: Bool) { super.viewWillDisappear(animated); stopSession() }
    private func startSession(onFail: (String, Bool) -> Void) {
        guard !configured else { queue.async { if !self.session.isRunning { self.session.startRunning() } }; return }
        guard let dev = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: dev), session.canAddInput(input) else { return onFail("Camera unavailable. Paste your pairing link instead.", false) }
        let out = AVCaptureMetadataOutput(); guard session.canAddOutput(out) else { return onFail("Camera unavailable. Paste your pairing link instead.", false) }
        session.beginConfiguration(); session.addInput(input); session.addOutput(out); out.setMetadataObjectsDelegate(self, queue: .main)
        if out.availableMetadataObjectTypes.contains(.qr) { out.metadataObjectTypes = [.qr] }; session.commitConfiguration(); configured = true
        let l = AVCaptureVideoPreviewLayer(session: session); l.videoGravity = .resizeAspectFill; l.frame = view.bounds; view.layer.insertSublayer(l, at: 0); preview = l
        queue.async { [weak self] in self?.session.startRunning() }
    }
    private func stopSession() { queue.async { [weak self] in guard let self, self.session.isRunning else { return }; self.session.stopRunning() } }
    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput metadataObjects: [AVMetadataObject], from connection: AVCaptureConnection) {
        guard !handled else { return }
        for obj in metadataObjects {
            guard let code = obj as? AVMetadataMachineReadableCodeObject, code.type == .qr, let raw = code.stringValue?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { continue }
            if let t = Pairing.parseTicket(raw), (raw.lowercased().hasPrefix("hive://") || !t.code.isEmpty || Link.shared.hasPreservedToken) { handled = true; UINotificationFeedbackGenerator().notificationOccurred(.success); stopSession(); onScanned(raw); return }
            hint.text = "Not a Hive pairing QR code."; hint.textColor = HiveTheme.ui(HiveTheme.alertHex)
        }
    }
}

@objc(HiveLink) public final class Link: NSObject, URLSessionWebSocketDelegate {
    @objc public static let shared = Link()
    static let changed = Notification.Name("hive.changed")
    static let protocolVersion = 1
#if !HIVE_APPSTORE
    var calls: ((String, String, String, @escaping (Int, String) -> Void) -> Void)? { didSet { if calls != nil { phoneControlPrompted = false }; changed() } }
    @objc public var control = "" { didSet { changed() } }
    @objc public var onRequestPhoneControl: (() -> Void)?
    static let autoStartControlKey = "HiveAutoStartPhoneControl"
    private(set) var phoneControlRequested = false, phoneControlPrompted = false
    private(set) var update: URL?, latestInstallURL: URL?
    private var lastUpdateCheckAt: Date = .distantPast
    var autoStartPhoneControl: Bool {
        get { UserDefaults.standard.bool(forKey: Self.autoStartControlKey) }
        set { UserDefaults.standard.set(newValue, forKey: Self.autoStartControlKey); changed() }
    }
    @objc public func requestPhoneControl() {
        phoneControlPrompted = false; phoneControlRequested = true
        if calls == nil && control.isEmpty { control = "Starting phone control…" }
        changed()
        onRequestPhoneControl?()
    }
    func dismissPhoneControlPrompt() {
        phoneControlPrompted = false
        if !phoneControlRequested { control = "" }
        changed()
    }
#endif
    private(set) var pairing: Pairing?, wsConnected = false, httpConnected = false, hostOffline = false, refused = false, wsRefused = false, pairNote = "", migrationReason: PairingMigrationReason?
    private var wsSession: URLSession?, httpSession: URLSession?, socket: URLSessionWebSocketTask?, failing = false, retry = 0, busy = false, probeGen = 0, infoCheckedFor: String?
    private var reconnectWork: DispatchWorkItem?, probeWork: DispatchWorkItem?, observersInstalled = false, wsPingPending = false, pathMonitor: NWPathMonitor?
    private(set) var activeBase: URL?
    static var version: String { (Bundle.main.object(forInfoDictionaryKey: "HiveVersion") as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "dev" }
    var connected: Bool { wsConnected || (httpConnected && !hostOffline && !refused) }
    var needsReconnect: Bool { migrationReason != nil || refused }
    var hasPreservedToken: Bool { Pairing.loadPreservedToken() != nil }
    var pairingInProgress: Bool { busy }
    var isSilentMigrationNote: Bool { migrationReason != nil && (pairNote == "Connection expired — pair again." || pairNote == "Server unreachable — pair again.") }
    var reconnectTitle: String { needsReconnect ? "Reconnect to Hive" : "Pair with Hive" }
    var reconnectGuidance: String { "Open Settings → Devices on your computer." }
    var dashboardURL: URL? {
        guard let p = pairing, let base = activeBase else { return nil }
        return URL(string: "\(base.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")))/#key=\(p.token.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? p.token)")
    }

    @objc public func start() {
        HiveShortcuts.updateAppShortcutParameters()
        let boot = Pairing.loadAndMigrate(); pairing = boot.pairing; migrationReason = boot.migrationReason; pairNote = boot.note ?? ""
        if !observersInstalled {
            observersInstalled = true
            for n in [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification] { NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { [weak self] _ in self?.appDidBecomeActive() } }
            NotificationCenter.default.addObserver(forName: UserDefaults.didChangeNotification, object: nil, queue: .main) { [weak self] _ in self?.syncManagedConfig() }
            let mon = NWPathMonitor()
            mon.pathUpdateHandler = { [weak self] path in
                guard path.status == .satisfied else { return }
                DispatchQueue.main.async { guard let self, self.pairing != nil, !self.wsConnected else { return }; self.retry = 0; self.retryNow() }
            }
            mon.start(queue: DispatchQueue.global(qos: .utility)); pathMonitor = mon
        }
        if pairing != nil { connect() } else { changed() }
#if !HIVE_APPSTORE
        checkPublishedUpdate()
#endif
        if UserDefaults.standard.bool(forKey: WakeWordListener.prefKey) { WakeWordListener.shared.setEnabled(true) { _ in } }
        Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { [weak self] _ in
            guard let self else { return }
            if let ws = self.socket {
                if self.wsPingPending { self.wsPingPending = false; self.reconnect(ws); return }
                self.wsPingPending = true
                ws.sendPing { [weak self] err in DispatchQueue.main.async { guard let self, ws == self.socket else { return }; self.wsPingPending = false; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
            } else if self.pairing != nil && !self.refused {
                if self.reconnectWork == nil { self.connect() } else { self.probeServerNow() }
            }
        }
    }

    @objc public func appDidBecomeActive() {
        syncManagedConfig()
#if !HIVE_APPSTORE
        if Date().timeIntervalSince(lastUpdateCheckAt) > 300 { checkPublishedUpdate() }
#endif
        guard pairing != nil else { return }; retry = 0; retryNow(); probeServerNow()
    }
    @discardableResult @objc public func handleOpenURL(_ url: URL) -> Bool {
        let raw = url.absoluteString.trimmingCharacters(in: .whitespacesAndNewlines)
#if !HIVE_APPSTORE
        if url.scheme?.lowercased() == "hive" {
            let host = (url.host ?? "").lowercased(), p = url.path.lowercased()
            if host == "phone-control" || host == "automation" || p.contains("phone-control") || p.contains("automation") {
                requestPhoneControl(); return true
            }
        }
#endif
        guard let t = Pairing.parseTicket(raw), !t.code.isEmpty || hasPreservedToken else { return false }
        pair(ticket: raw); return true
    }
    private func syncManagedConfig() {
        guard let m = Pairing.loadManaged(fallbackToken: pairing?.token ?? Pairing.loadPreservedToken()), Pairing.isUsableURL(m.url) else { return }
        if pairing == nil || (pairing?.url != m.url && m.url.lowercased().hasPrefix("https://")) { m.save(); migrationReason = nil; pairNote = ""; adopt(m) }
    }

#if !HIVE_APPSTORE
    func checkPublishedUpdate(_ completion: ((URL?) -> Void)? = nil) {
        lastUpdateCheckAt = Date()
        guard let url = URL(string: "https://agenticaiuw.github.io/hive/phone.json?t=\(Int(Date().timeIntervalSince1970))") else { completion?(nil); return }
        let cur = Int((Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String) ?? "") ?? 0
        var req = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        req.setValue("no-cache", forHTTPHeaderField: "Cache-Control")
        URLSession.shared.dataTask(with: req) { [weak self] data, _, _ in
            guard let data, let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any], let raw = obj["install"] as? String, let u = URL(string: raw), u.scheme == "itms-services" else { DispatchQueue.main.async { completion?(nil) }; return }
            DispatchQueue.main.async { self?.latestInstallURL = u; if (obj["build"] as? Int ?? 0) > cur { self?.update = u }; self?.changed(); completion?(u) }
        }.resume()
    }
#endif

    func retryNow() {
        reconnectWork?.cancel(); reconnectWork = nil; guard pairing != nil else { return }
        guard let ws = socket else { connect(); return }
        probeServerNow()
        if !wsPingPending {
            wsPingPending = true
            ws.sendPing { [weak self] err in DispatchQueue.main.async { guard let self, ws == self.socket else { return }; self.wsPingPending = false; if err != nil { self.reconnect(ws) } else { self.retry = 0; self.failing = false } } }
        }
    }

    func disconnect() {
        Pairing.clear()
#if !HIVE_APPSTORE
        update = nil
#endif
        reconnectWork?.cancel(); reconnectWork = nil; probeWork?.cancel(); probeWork = nil; probeGen += 1
        pairing = nil; migrationReason = nil; refused = false; failing = false; hostOffline = false; retry = 0; wsConnected = false; httpConnected = false; activeBase = nil; infoCheckedFor = nil; pairNote = ""
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); wsSession?.invalidateAndCancel(); wsSession = nil; httpSession?.invalidateAndCancel(); httpSession = nil; changed()
    }

    func pair(ticket raw: String) { pair(ticket: raw, redirectsLeft: 2) }
    private func pair(ticket raw: String, redirectsLeft: Int) {
        guard !busy else { return }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if Pairing.isLegacyPeerURL(trimmed) { pairNote = "Link expired — scan a new QR code."; changed(); return }
        guard let t = Pairing.parseTicket(trimmed) else { pairNote = "Invalid pairing link."; changed(); return }
        guard Pairing.isUsableURL(t.url), let base = URL(string: t.url) else { pairNote = "Local address isn’t reachable from iPhone."; changed(); return }
        let existingTok = t.code.isEmpty ? (pairing?.token ?? Pairing.loadPreservedToken()) : nil
        if t.code.isEmpty && existingTok == nil { pairNote = "Link is missing a pairing code."; changed(); return }
        busy = true; pairNote = t.code.isEmpty ? "Reconnecting…" : "Pairing…"; changed()
        var r = URLRequest(url: base.appendingPathComponent(t.code.isEmpty ? "api/login" : "api/pair/phone")); r.httpMethod = "POST"; r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let tok = existingTok { r.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization"); r.httpBody = safeJSONData(["token": tok]) }
        else { r.httpBody = safeJSONData(["code": t.code, "kind": "phone", "name": UIDevice.current.name]) }
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 20
        URLSession(configuration: cfg).dataTask(with: r) { [weak self] data, res, err in
            DispatchQueue.main.async {
                guard let self else { return }; self.busy = false
                if let err { self.pairNote = "Couldn’t reach server: \(err.localizedDescription)"; self.changed(); return }
                let http = res as? HTTPURLResponse, st = http?.statusCode ?? 0, obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
                if st == 410, redirectsLeft > 0, let next = Pairing.canonicalURL(fromStatus: st, headers: http?.allHeaderFields ?? [:], body: obj, currentURL: t.url) { self.pair(ticket: t.code.isEmpty ? next : "\(next)#\(t.code)", redirectsLeft: redirectsLeft - 1); return }
                let tok = existingTok ?? (obj["token"] as? String ?? "")
                guard st == 200, tok.count >= 40 else { self.pairNote = t.code.isEmpty ? "Scan a fresh QR code or paste your link." : ((obj["error"] as? String) ?? "Pairing failed (HTTP \(st))."); self.changed(); return }
                let found = Pairing(url: Pairing.canonicalURL(fromStatus: st, headers: http?.allHeaderFields ?? [:], body: obj, currentURL: t.url) ?? t.url, token: tok)
                found.save(); self.migrationReason = nil; self.pairNote = ""; self.adopt(found)
            }
        }.resume()
    }

    private func adopt(_ found: Pairing) {
#if !HIVE_APPSTORE
        update = nil
#endif
        reconnectWork?.cancel(); reconnectWork = nil; probeWork?.cancel(); probeWork = nil; probeGen += 1
        pairing = found; migrationReason = nil; refused = false; failing = false; hostOffline = false; retry = 0; wsConnected = false; httpConnected = false; activeBase = nil; infoCheckedFor = nil
        let old = socket; socket = nil; old?.cancel(with: .goingAway, reason: nil); wsSession?.invalidateAndCancel(); wsSession = nil; httpSession?.invalidateAndCancel(); httpSession = nil; changed(); connect()
    }

    private func ensureHTTPSession() -> URLSession {
        if let s = httpSession { return s }
        let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 20; cfg.timeoutIntervalForResource = 30; cfg.httpShouldSetCookies = true; cfg.httpCookieAcceptPolicy = .always
        let s = URLSession(configuration: cfg); httpSession = s; return s
    }

    private func connect() {
        guard socket == nil, let p = pairing else { return }
        guard Pairing.isUsableURL(p.url), let base = p.baseURL else {
            let boot = Pairing.loadAndMigrate(); if let recovered = boot.pairing, recovered != p { adopt(recovered); return }
            pairing = nil; migrationReason = boot.migrationReason ?? .unreachableLoopback; pairNote = boot.note ?? "Pair again to reconnect."; changed(); return
        }
        activeBase = base; changed(); probeServerNow()
        if wsSession == nil { let cfg = URLSessionConfiguration.ephemeral; cfg.timeoutIntervalForRequest = 25; cfg.timeoutIntervalForResource = 30; cfg.waitsForConnectivity = true; wsSession = URLSession(configuration: cfg, delegate: self, delegateQueue: .main) }
        var comps = URLComponents(url: base.appendingPathComponent("phone/device"), resolvingAgainstBaseURL: false)!; comps.scheme = base.scheme == "https" ? "wss" : "ws"
        var r = URLRequest(url: comps.url!)
        r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("phone:iphone", forHTTPHeaderField: "X-Hive-Node")
        r.setValue(Link.version, forHTTPHeaderField: "X-Hive-Version"); r.setValue(Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String, forHTTPHeaderField: "X-Hive-Build"); r.setValue("\(Link.protocolVersion)", forHTTPHeaderField: "X-Hive-Protocol")
#if HIVE_APPSTORE
        r.setValue("appstore", forHTTPHeaderField: "X-Hive-Edition")
#else
        r.setValue("poweruser", forHTTPHeaderField: "X-Hive-Edition")
#endif
        let ws = wsSession!.webSocketTask(with: r); ws.maximumMessageSize = 16 << 20; socket = ws; ws.resume(); receive(ws)
    }

    func probeServerNow() {
        probeWork?.cancel(); probeWork = nil; guard let p = pairing, let base = p.baseURL else { return }
        probeGen += 1; let gen = probeGen, session = ensureHTTPSession()
        Task { [weak self] in
            guard let self else { return }
            let (st, http, data) = await self.authedCall(session: session, base: base, token: p.token, method: "GET", path: "api/me", body: nil)
            await MainActor.run {
                guard self.probeGen == gen, self.pairing == p else { return }
                let obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
                if let http { self.observeHTTPResponse(http, data: data) }
                guard self.pairing == p else { return }
                if st == 200 {
                    self.httpConnected = true; self.hostOffline = false; self.refused = false; self.failing = false
                    if self.pairNote.hasPrefix("Waiting for") { self.pairNote = "" }; self.changed()
                    if self.infoCheckedFor != p.url {
                        self.infoCheckedFor = p.url
                        Task { [weak self] in guard let self else { return }; let (_, ih, id) = await self.authedCall(session: session, base: base, token: p.token, method: "GET", path: "api/server/info", body: nil); await MainActor.run { if self.probeGen == gen, self.pairing == p, let ih { self.observeHTTPResponse(ih, data: id) } } }
                    }
                } else if st == 410 {
                    Task { [weak self] in guard let self else { return }; let (_, mh, md) = await self.authedCall(session: session, base: base, token: p.token, method: "POST", path: "api/node/hello", body: Data("{}".utf8)); await MainActor.run { if self.probeGen == gen, self.pairing == p, let mh { self.observeHTTPResponse(mh, data: md) } } }
                } else if st == 503 && (obj["host_offline"] as? Bool == true || obj["edge_online"] as? Bool == true) {
                    self.httpConnected = false; self.hostOffline = true; self.refused = false; self.changed(); self.scheduleProbe(after: 3)
                } else if st == 401 || st == 403 { self.httpConnected = false; self.hostOffline = false; self.refused = true; self.changed() }
                else if st == 0 || st >= 500 { if !self.wsConnected { self.httpConnected = false; self.changed() }; self.scheduleProbe(after: 5) }
            }
        }
    }

    private func scheduleProbe(after s: Int) { probeWork?.cancel(); let w = DispatchWorkItem { [weak self] in self?.probeServerNow() }; probeWork = w; DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(s), execute: w) }

    private func authedCall(session: URLSession, base: URL, token: String, method: String, path: String, body: Data?) async -> (Int, HTTPURLResponse?, Data?) {
        func once(bearer: Bool) async -> (Int, HTTPURLResponse?, Data?) {
            var r = URLRequest(url: base.appendingPathComponent(path)); r.httpMethod = method
            if bearer { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
            if let body { r.setValue("application/json", forHTTPHeaderField: "Content-Type"); r.httpBody = body }
            do { let (d, res) = try await session.data(for: r); let h = res as? HTTPURLResponse; return (h?.statusCode ?? 0, h, d) } catch { return (0, nil, nil) }
        }
        let first = await once(bearer: true); guard first.0 == 401 || first.0 == 403 else { return first }
        var login = URLRequest(url: base.appendingPathComponent("api/login")); login.httpMethod = "POST"; login.setValue("application/json", forHTTPHeaderField: "Content-Type")
        login.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization"); login.httpBody = safeJSONData(["token": token])
        guard let (ld, lres) = try? await session.data(for: login), let lh = lres as? HTTPURLResponse else { return first }
        if lh.statusCode == 410 { return (410, lh, ld) }
        guard lh.statusCode == 200 else { return (lh.statusCode, lh, ld) }
        return await once(bearer: false)
    }

    func observeHTTPResponse(_ http: HTTPURLResponse, data: Data?) {
        guard let p = pairing else { return }
        let obj = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
        if let next = Pairing.canonicalURL(fromStatus: http.statusCode, headers: http.allHeaderFields, body: obj, currentURL: p.url) { migrateToCanonicalURL(next, preserving: p) }
        else if p.url.lowercased().hasPrefix("https://"), !Pairing.isLoopbackURL(p.url) { PairingStore.shared.recordEdgeURL(p.url) }
    }

    func applyCanonicalURLHint(movedTo: String?, edgeURL: String?) {
        guard let p = pairing else { return }
        var body: [String: Any] = [:]; if let movedTo, !movedTo.isEmpty { body["moved_to"] = movedTo }; if let edgeURL, !edgeURL.isEmpty { body["edge_url"] = edgeURL }
        if let next = Pairing.canonicalURL(fromStatus: (movedTo?.isEmpty == false) ? 410 : 200, headers: [:], body: body, currentURL: p.url) { migrateToCanonicalURL(next, preserving: p) }
    }

    private func migrateToCanonicalURL(_ next: String, preserving p: Pairing) {
        guard next != p.url, Pairing.isUsableURL(next) else { return }
        let upgraded = Pairing(url: next, token: p.token); upgraded.save(); pairNote = "Updated server to \(upgraded.label)."; adopt(upgraded)
    }

    public func urlSession(_ s: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol p: String?) {
        guard webSocketTask == socket else { return }; wsConnected = true; wsRefused = false; wsPingPending = false; hostOffline = false; failing = false; retry = 0; refused = false; changed(); probeServerNow()
#if !HIVE_APPSTORE
        sendDeveloperIdentity()
#endif
    }

#if !HIVE_APPSTORE
    @objc public func saveDeveloperIdentity(_ device: String) { UserDefaults.standard.set(device, forKey: "HiveIdentityToSend"); sendDeveloperIdentity() }
    @objc public func setPairingKeepAlive(_ on: Bool) { PairingKeepAlive.shared.setActive(on) }
    private func sendDeveloperIdentity() {
        guard connected, let dev = UserDefaults.standard.string(forKey: "HiveIdentityToSend"), let p = pairing, let base = activeBase,
              let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first, let id = try? Data(contentsOf: docs.appendingPathComponent("developer-pairing.plist")) else { return }
        var r = URLRequest(url: base.appendingPathComponent("phone/bootstrap/\(dev)")); r.httpMethod = "POST"; r.setValue("Bearer \(p.token)", forHTTPHeaderField: "Authorization"); r.setValue("application/x-plist", forHTTPHeaderField: "Content-Type"); r.httpBody = id
        ensureHTTPSession().dataTask(with: r) { _, res, _ in if let c = (res as? HTTPURLResponse)?.statusCode, c == 200 || c == 409 { UserDefaults.standard.removeObject(forKey: "HiveIdentityToSend") } }.resume()
    }
#endif

    private func changed() { NotificationCenter.default.post(name: Link.changed, object: nil) }
    var summary: String {
        if !pairNote.isEmpty { return pairNote }
        if migrationReason != nil { return "Connection expired — pair again." }
        guard let p = pairing else { return "Not paired" }
        if refused { return "Session expired — pair again." }
        if hostOffline { return "Waiting for your computer…" }
        return connected ? p.label : "Connecting…"
    }

    private func reconnect(_ ws: URLSessionWebSocketTask) {
        guard ws == socket else { return }; socket = nil; failing = true; wsConnected = false; wsPingPending = false
        let http = ws.response as? HTTPURLResponse, st = http?.statusCode ?? 0
        if let http { observeHTTPResponse(http, data: nil) }
        if st == 401 || st == 403 { wsRefused = true; if !httpConnected { refused = true } }
        probeServerNow(); ws.cancel(with: .goingAway, reason: nil); changed()
#if !HIVE_APPSTORE
        let pcActive = calls != nil
#else
        let pcActive = false
#endif
        let delay = pcActive ? min(10, 1 << min(retry, 3)) : (refused ? 60 : (httpConnected ? 45 : min(30, 1 << min(retry, 5)))); retry += 1
        reconnectWork?.cancel(); let work = DispatchWorkItem { [weak self] in guard let self, self.socket == nil, self.pairing != nil else { return }; self.reconnectWork = nil; self.connect() }
        reconnectWork = work; DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(delay), execute: work)
    }

    private func receive(_ ws: URLSessionWebSocketTask) {
        ws.receive { [weak self] res in
            DispatchQueue.main.async {
                guard let self, ws == self.socket else { return }
                switch res {
                case .failure: self.reconnect(ws)
                case .success(let msg):
                    self.refused = false; self.failing = false
                    let data: Data? = switch msg { case .string(let s): s.data(using: .utf8); case .data(let d): d; @unknown default: nil }
                    if let data, let cmd = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] {
                        if cmd["moved_to"] != nil || cmd["edge_url"] != nil { self.applyCanonicalURLHint(movedTo: cmd["moved_to"] as? String, edgeURL: cmd["edge_url"] as? String) }
                        else if cmd.keys.contains("update") {
#if !HIVE_APPSTORE
                            self.update = (cmd["update"] as? String).flatMap(URL.init(string:)).flatMap { $0.scheme == "itms-services" ? $0 : nil }; self.changed()
#endif
                        } else if let ping = cmd["ping"], !(ping is NSNull) {
                            self.wsConnected = true; self.retry = 0
                            if let pong = safeJSONString(["pong": ping]) {
                                ws.send(.string(pong)) { [weak self] err in if err != nil { DispatchQueue.main.async { self?.reconnect(ws) } } }
                            }
                        } else { self.forward(cmd, ws) }
                    }
                    self.receive(ws)
                }
            }
        }
    }

    private static let routes = try! NSRegularExpression(pattern: "^/(status|screenshot|session|wda)(/|\\?|$)")

    private func forward(_ cmd: [String: Any], _ ws: URLSessionWebSocketTask) {
        guard let path = cmd["path"] as? String, let method = cmd["method"] as? String, let id = cmd["id"] as? String, let body = cmd["body"] as? String,
              Link.routes.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)) != nil, !path.contains(".."), !path.contains("%"), !path.contains("\\"), ["GET", "POST", "DELETE"].contains(method) else { return }
#if HIVE_APPSTORE
        let off = ["value": ["error": "unsupported", "message": "Hive App Store Edition includes Dashboard, Safari Extension, and Voice Shortcuts. Full device screen control requires the power-user build."]]
        return reply(id, 501, safeJSONString(off) ?? "", ws)
#else
        guard let calls else {
            if autoStartPhoneControl && !phoneControlRequested { requestPhoneControl() }
            else if !phoneControlRequested && !phoneControlPrompted {
                phoneControlPrompted = true; control = "An agent requested Phone Control."
                changed()
                if UIApplication.shared.applicationState != .active {
                    let c = UNMutableNotificationContent(); c.title = "Hive Phone Control"; c.body = "An agent wants to automate your iPhone. Open Hive to allow."
                    UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "hive.phone.control", content: c, trigger: nil))
                }
            }
            let msg = phoneControlRequested ? (control.isEmpty ? "Phone control is starting on iPhone." : control) : "Phone control is paused on iPhone. Tap Phone Control in Hive (or run the Start Phone Control Shortcut) to enable it."
            let off = ["value": ["error": "phone control is off", "message": msg]]
            return reply(id, 503, safeJSONString(off) ?? "", ws)
        }
        Link.performControl { [weak self] in calls(method, path, body) { [weak self] st, txt in self?.reply(id, st, txt, ws) } }
#endif
    }

    static func performControl(_ work: @escaping () -> Void) { CFRunLoopPerformBlock(CFRunLoopGetMain(), RunLoop.Mode.common.rawValue as CFString, work); CFRunLoopWakeUp(CFRunLoopGetMain()) }

    private func reply(_ id: String, _ st: Int, _ txt: String, _ ws: URLSessionWebSocketTask) {
        let (s, t) = txt.utf8.count > 12 << 20 ? (502, "{\"error\":\"response too large\"}") : (st, txt)
        // Stay strictly below Cloudflare Workers' 1 MiB incoming WebSocket frame limit by chunking large payloads.
        let chunkLimit = 384 * 1024
        if t.utf8.count <= chunkLimit {
            guard let str = safeJSONString(["id": id, "status": s, "body": t]) else { return }
            ws.send(.string(str)) { [weak self] err in if err != nil { DispatchQueue.main.async { self?.reconnect(ws) } } }
            return
        }
        var chunks: [String] = []
        var idx = t.startIndex
        while idx < t.endIndex {
            var bytes = 0
            var end = idx
            while end < t.endIndex {
                let next = t.index(after: end)
                let step = t[end..<next].utf8.count
                if bytes + step > chunkLimit && end > idx { break }
                bytes += step; end = next
            }
            chunks.append(String(t[idx..<end])); idx = end
        }
        func sendNext(_ i: Int) {
            guard i < chunks.count, ws == self.socket else { return }
            guard let frame = safeJSONString(["id": id, "status": s, "chunk_idx": i, "chunk_total": chunks.count, "chunk": chunks[i]]) else { return }
            ws.send(.string(frame)) { [weak self] err in
                DispatchQueue.main.async {
                    guard let self else { return }
                    if err != nil { self.reconnect(ws) } else { sendNext(i + 1) }
                }
            }
        }
        sendNext(0)
    }

    func sendVoiceRequest(_ text: String) async -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "Say a command for Hive." }
        guard let p = pairing ?? Pairing.load() else { return "Connect Hive on this iPhone first." }
        guard let base = p.baseURL else { return "Couldn't reach your Hive Server." }
        let payload = safeJSONData(["text": trimmed, "node": "phone:iphone", "client_msg_id": UUID().uuidString])
        let session = await MainActor.run { self.ensureHTTPSession() }
        let (st, http, data) = await authedCall(session: session, base: base, token: p.token, method: "POST", path: "api/requests", body: payload)
        if let http { await MainActor.run { self.observeHTTPResponse(http, data: data) } }
        if st == 200 { return "Sent to Hive." }
        if st == 410, let m = await MainActor.run(body: { self.pairing }), m.url != p.url, let nb = m.baseURL {
            let (st2, _, _) = await authedCall(session: session, base: nb, token: m.token, method: "POST", path: "api/requests", body: payload)
            return st2 == 200 ? "Sent to Hive." : "Hive Server refused that request."
        }
        return st == 0 ? "Couldn't reach your Hive Server." : "Hive Server refused that request."
    }
}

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

#if !HIVE_APPSTORE
private struct PhoneControlSheet: View {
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
                    Text(active ? "Active for this session" : (starting ? (Link.shared.control.isEmpty ? "Starting…" : Link.shared.control) : "Off by default")).font(HiveTheme.bodyFont(.semibold)).foregroundStyle(active ? HiveTheme.accent : HiveTheme.muted)
                    Text("Phone automation stays off when you open Hive to check tasks or projects. Start it only when you want an agent to control your screen — here, via the Start Phone Control Shortcut, or via hive://phone-control.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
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
                        Text("Auto-start when an agent requests phone control").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
                    }.tint(HiveTheme.accent).onChange(of: autoStart) { _, v in Link.shared.autoStartPhoneControl = v }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}
#endif

private struct VoiceWakeWordSheet: View {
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
                            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(HiveTheme.line)).foregroundStyle(HiveTheme.fg)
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

                DisclosureGroup("In-app continuous listening (optional)", isExpanded: $showBackground) {
                    VStack(alignment: .leading, spacing: 8) {
                        Toggle(isOn: Binding(get: { wake.active }, set: { v in onToggleContinuous(v) })) {
#if HIVE_APPSTORE
                            Text("Listen for “hive <command>” while Hive is open").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
#else
                            Text("Listen for “hive <command>” while open/minimized").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.fg)
#endif
                        }.tint(HiveTheme.accent)
                        if !wake.lastHeard.isEmpty {
                            Text("Last heard: “\(wake.lastHeard)”").font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.muted)
                        }
                        if !wake.lastError.isEmpty {
                            Text(wake.lastError).font(HiveTheme.metaFont()).foregroundStyle(HiveTheme.alert)
                        }
                    }.padding(.top, 6)
                }.font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted).tint(HiveTheme.muted)
                    .padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}

#if HIVE_APPSTORE
private struct AppStoreEditionSheet: View {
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
                            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(HiveTheme.line)).foregroundStyle(HiveTheme.fg)
                    }
                }.padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))

                DisclosureGroup("Optional power-user device automation", isExpanded: $showPowerUser) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Standard App Store apps cannot automate touches inside other iOS apps. If you need full cross-app iPhone screen control, build or self-sign the open-source power-user companion from the Hive GitHub repository (github.com/agenticaiuw/hive) with SideStore or Xcode.").font(HiveTheme.bodyFont()).foregroundStyle(HiveTheme.muted).fixedSize(horizontal: false, vertical: true)
                    }.padding(.top, 6)
                }.font(HiveTheme.bodyFont(.medium)).foregroundStyle(HiveTheme.muted).tint(HiveTheme.muted)
                    .padding(14).background(HiveTheme.card, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(HiveTheme.line))
            }.padding(18)
        }.scrollIndicators(.never).background(HiveTheme.bg).preferredColorScheme(.dark)
    }
}
#endif
@MainActor final class LocalSpeechModel {
    static let shared = LocalSpeechModel()
    private(set) var status = "unsupported"
    private(set) var progress: Double = 0
    private(set) var lastError = ""

    func jsPayload() -> String {
        let obj: [String: Any] = ["status": status, "progress": progress.isFinite ? progress : 0, "error": lastError]
        guard JSONSerialization.isValidJSONObject(obj), let d = try? JSONSerialization.data(withJSONObject: obj), let s = String(data: d, encoding: .utf8) else { return "{\"status\":\"unsupported\"}" }
        return s
    }

    func refresh() async {
        if status == "downloading" { return }
        if #available(iOS 26.0, *) {
            let loc = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) ?? Locale(identifier: "en-US")
            let mod = SpeechTranscriber(locale: loc, preset: .progressiveTranscription)
            switch await AssetInventory.status(forModules: [mod]) {
            case .installed: status = "installed"; progress = 1
            case .downloading: status = "downloading"
            case .supported: status = "supported"; progress = 0
            case .unsupported: status = "unsupported"
            @unknown default: status = "unsupported"
            }
        } else {
            let ok = SFSpeechRecognizer(locale: Locale(identifier: "en-US"))?.supportsOnDeviceRecognition == true
            status = ok ? "installed" : "unsupported"
        }
    }

    func download(onProgress: @escaping () -> Void) async {
        guard status != "downloading" else { return }
        lastError = ""
        guard #available(iOS 26.0, *) else {
            lastError = "On-device model download requires iOS 26 or newer."
            return
        }
        status = "downloading"; progress = 0.05; onProgress()
        do {
            let loc = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: "en-US")) ?? Locale(identifier: "en-US")
            let mod = SpeechTranscriber(locale: loc, preset: .progressiveTranscription)
            if let req = try await AssetInventory.assetInstallationRequest(supporting: [mod]) {
                let poller = Task { @MainActor in
                    while !Task.isCancelled && self.status == "downloading" {
                        self.progress = max(0.05, req.progress.fractionCompleted)
                        onProgress()
                        try? await Task.sleep(for: .milliseconds(350))
                    }
                }
                defer { poller.cancel() }
                try await req.downloadAndInstall()
            }
            await refresh()
        } catch {
            lastError = error.localizedDescription
            status = "supported"; progress = 0
        }
        onProgress()
    }
}

#if !HIVE_APPSTORE
/// Keeps Hive alive in the background ONLY while the user switches to Settings → Developer Mode to tap Hive for pairing.
final class PairingKeepAlive {
    static let shared = PairingKeepAlive()
    private let engine = AVAudioEngine()
    private var node: AVAudioSourceNode?
    private var running = false

    func setActive(_ on: Bool) {
        DispatchQueue.main.async {
            if !on {
                guard self.running else { return }
                self.running = false
                if self.engine.isRunning { self.engine.stop() }
                if let n = self.node { self.engine.detach(n); self.node = nil }
                return
            }
            guard !self.running, !WakeWordListener.shared.active else { return }
            do {
                let s = AVAudioSession.sharedInstance()
                try s.setCategory(.playback, mode: .default, options: [.mixWithOthers])
                try s.setActive(true)
                let src = AVAudioSourceNode { _, _, frameCount, audioBufferList -> OSStatus in
                    let abl = UnsafeMutableAudioBufferListPointer(audioBufferList)
                    for b in abl { if let p = b.mData { memset(p, 0, Int(b.mDataByteSize)) } }
                    return noErr
                }
                self.node = src
                self.engine.attach(src)
                self.engine.connect(src, to: self.engine.mainMixerNode, format: nil)
                self.engine.mainMixerNode.outputVolume = 0
                try self.engine.start()
                self.running = true
            } catch {
                self.running = false
            }
        }
    }
}
#endif

final class WakeWordListener: NSObject, ObservableObject, @unchecked Sendable {
    static let shared = WakeWordListener(), prefKey = "HiveWakeWordEnabled"
    private let engine = AVAudioEngine(), bufLock = NSLock()
    private var recognizer = SFSpeechRecognizer(locale: Locale(identifier: "en-US")) ?? SFSpeechRecognizer()
    private var req: SFSpeechAudioBufferRecognitionRequest?, task: SFSpeechRecognitionTask?, debounce: DispatchWorkItem?, renewTimer: DispatchWorkItem?
    private var lastSent = "", tapInstalled = false, preferOnDevice = true, observersAdded = false
    @Published private(set) var active = false
    @Published private(set) var lastError = ""
    @Published private(set) var lastHeard = ""

    static func extractCommand(from transcript: String) -> String? {
        let words = transcript.split { !$0.isLetter && !$0.isNumber }.map(String.init)
        guard let i = words.lastIndex(where: { $0.lowercased() == "hive" }), i + 1 < words.count else { return nil }
        let cmd = words[(i + 1)...].joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        return cmd.count >= 3 ? cmd : nil
    }

    func setEnabled(_ on: Bool, done: @escaping (String?) -> Void) {
        UserDefaults.standard.set(on, forKey: Self.prefKey)
        if !on { stop(); done(nil); return }
        SFSpeechRecognizer.requestAuthorization { auth in
            guard auth == .authorized else { DispatchQueue.main.async { UserDefaults.standard.set(false, forKey: Self.prefKey); done("Enable Speech Recognition in iOS Settings for Hive.") }; return }
            AVAudioApplication.requestRecordPermission { ok in DispatchQueue.main.async {
                guard ok else { UserDefaults.standard.set(false, forKey: Self.prefKey); done("Enable Microphone access in iOS Settings for Hive.") ; return }
                UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
                self.lastError = ""; self.preferOnDevice = true
                self.startEngineAndRecognition()
                done(self.active ? nil : (self.lastError.isEmpty ? "Couldn't start audio session." : self.lastError))
            }}
        }
    }

    private func installObserversIfNeeded() {
        guard !observersAdded else { return }
        observersAdded = true
        let nc = NotificationCenter.default
        nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] n in
            guard let self, self.active,
                  let raw = n.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let kind = AVAudioSession.InterruptionType(rawValue: raw) else { return }
            if kind == .ended { self.startEngineAndRecognition() }
        }
        nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] n in
            guard let self, self.active,
                  let raw = n.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                  let reason = AVAudioSession.RouteChangeReason(rawValue: raw),
                  reason == .newDeviceAvailable || reason == .oldDeviceUnavailable || reason == .override else { return }
            self.startEngineAndRecognition()
        }
    }

    private func cancelTaskOnly() {
        debounce?.cancel(); debounce = nil
        renewTimer?.cancel(); renewTimer = nil
        task?.cancel(); task = nil
        bufLock.lock(); let old = req; req = nil; bufLock.unlock()
        old?.endAudio()
    }

    private func stop() {
        active = false
        cancelTaskOnly()
        if tapInstalled { engine.inputNode.removeTap(onBus: 0); tapInstalled = false }
        if engine.isRunning { engine.stop() }
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        NotificationCenter.default.post(name: Link.changed, object: nil)
    }

    // Keep AVAudioEngine running continuously across background / screen-off states so iOS never revokes audio background mode.
    private func startEngineAndRecognition() {
        installObserversIfNeeded()
#if !HIVE_APPSTORE
        PairingKeepAlive.shared.setActive(false)
#endif
        cancelTaskOnly()
        do {
            let s = AVAudioSession.sharedInstance()
            try s.setCategory(.playAndRecord, mode: .spokenAudio, options: [.defaultToSpeaker, .allowBluetoothHFP, .allowBluetoothA2DP, .mixWithOthers])
            try s.setActive(true)
            let input = engine.inputNode
            let fmt = input.outputFormat(forBus: 0)
            guard fmt.sampleRate > 0, fmt.channelCount > 0 else { throw NSError(domain: "HiveVoice", code: 1, userInfo: [NSLocalizedDescriptionKey: "Microphone audio format unavailable"]) }
            if tapInstalled { input.removeTap(onBus: 0); tapInstalled = false }
            input.installTap(onBus: 0, bufferSize: 1024, format: fmt) { [weak self] buf, _ in
                guard let self else { return }
                self.bufLock.lock(); let cur = self.req; self.bufLock.unlock()
                cur?.append(buf)
            }
            tapInstalled = true
            engine.prepare()
            if !engine.isRunning { try engine.start() }
            active = true; lastError = ""
            NotificationCenter.default.post(name: Link.changed, object: nil)
            rotateRecognitionTask()
        } catch {
            active = false; lastError = error.localizedDescription
            NotificationCenter.default.post(name: Link.changed, object: nil)
        }
    }

    // Swap SFSpeechRecognizer request in-place WITHOUT stopping AVAudioEngine so background listening survives Apple's ~60s limit.
    private func rotateRecognitionTask() {
        guard active else { return }
        if !engine.isRunning { startEngineAndRecognition(); return }
        cancelTaskOnly()
        guard let rec = recognizer, rec.isAvailable else {
            lastError = "Speech recognizer temporarily unavailable — retrying…"
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in self?.rotateRecognitionTask() }
            return
        }
        let r = SFSpeechAudioBufferRecognitionRequest()
        r.shouldReportPartialResults = true
        if preferOnDevice && rec.supportsOnDeviceRecognition { r.requiresOnDeviceRecognition = true }
        bufLock.lock(); req = r; bufLock.unlock()
        // Proactively renew every 48s before Apple's 60s single-request cap fires an error.
        let renew = DispatchWorkItem { [weak self] in self?.rotateRecognitionTask() }
        renewTimer = renew
        DispatchQueue.main.asyncAfter(deadline: .now() + 48, execute: renew)
        task = rec.recognitionTask(with: r) { [weak self] res, err in
            DispatchQueue.main.async {
                guard let self, self.active else { return }
                if let txt = res?.bestTranscription.formattedString, let cmd = Self.extractCommand(from: txt), cmd != self.lastSent {
                    self.debounce?.cancel()
                    let w = DispatchWorkItem { [weak self] in
                        guard let self, self.active else { return }
                        self.lastSent = cmd; self.lastHeard = cmd; self.lastError = ""
                        AudioServicesPlaySystemSound(1113)
                        Task {
                            let reply = await Link.shared.sendVoiceRequest(cmd)
                            let c = UNMutableNotificationContent(); c.title = "Hive"; c.body = "\(reply) “\(cmd)”"
                            try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: c, trigger: nil))
                            DispatchQueue.main.async { if self.active { self.rotateRecognitionTask() } }
                        }
                    }
                    self.debounce = w; DispatchQueue.main.asyncAfter(deadline: .now() + 1.3, execute: w)
                }
                if let err {
                    if self.preferOnDevice && (err as NSError).code != 1110 { self.preferOnDevice = false }
                    self.lastError = err.localizedDescription
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.6) { [weak self] in self?.rotateRecognitionTask() }
                } else if res?.isFinal == true {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in self?.rotateRecognitionTask() }
                }
            }
        }
    }
}

// Pairing persistence, legacy iroh:/loopback migration, and canonical URL discovery live in ui/Pairing.swift.
