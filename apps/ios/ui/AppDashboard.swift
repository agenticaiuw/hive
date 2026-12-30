import CoreText
import Foundation
import UIKit
import WebKit

@objc(HiveDashboard) public final class Dashboard: UIViewController, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler, UIScrollViewDelegate {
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
        w.isHidden = false; if w.rootViewController?.presentedViewController == nil { w.makeKeyAndVisible() }; window = w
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

    let status = UILabel(), actions = UIStackView()
    let retryBtn = UIButton(type: .system), safari = UIButton(type: .system), voice = UIButton(type: .system)
    let pairOverlay = UIView(), pairCard = UIView(), pairTitle = UILabel(), pairSub = UILabel(), pairStatus = UILabel()
    let scanBtn = UIButton(type: .system), pasteBtn = UIButton(type: .system)
#if !HIVE_APPSTORE
    let control = UILabel(), card = UIView(), install = UIButton(type: .system), phoneBtn = UIButton(type: .system)
    let controlRow = UIStackView(), enableControlBtn = UIButton(type: .system), dismissControlBtn = UIButton(type: .system)
    var previewing = false
#else
    let editionBtn = UIButton(type: .system)
#endif
    var loadFailed = false, retryWork: DispatchWorkItem?, lastOnline = false
    lazy var web: WKWebView = {
        let cfg = WKWebViewConfiguration()
        cfg.allowsInlineMediaPlayback = true
        cfg.mediaTypesRequiringUserActionForPlayback = []
        cfg.userContentController.add(self, name: "hiveVoice")
        cfg.userContentController.add(self, name: "hiveApp")
        let noFocusZoomJS = """
        (function(){
          var m = document.querySelector('meta[name="viewport"]');
          if (!m) { m = document.createElement('meta'); m.name = 'viewport'; document.head && document.head.appendChild(m); }
          var c = (m.getAttribute('content') || 'width=device-width,initial-scale=1,viewport-fit=cover');
          if (!/maximum-scale/i.test(c)) m.setAttribute('content', c + ',maximum-scale=1.0');
        })();
        """
        cfg.userContentController.addUserScript(WKUserScript(source: noFocusZoomJS, injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        return WKWebView(frame: .zero, configuration: cfg)
    }()
    var shown: URL?, page = "nothing yet"

    // Hive's obsidian + crisp blue palette, Inter throughout. Dark only.
    static let bg = HiveTheme.ui(HiveTheme.bgHex), surface = HiveTheme.ui(HiveTheme.surfaceHex), line = HiveTheme.ui(HiveTheme.lineHex)
    static let strong = HiveTheme.ui(HiveTheme.strongHex), text = HiveTheme.ui(HiveTheme.fgHex), muted = HiveTheme.ui(HiveTheme.mutedHex), faint = HiveTheme.ui(HiveTheme.faintHex)
    static let accent = HiveTheme.ui(HiveTheme.accentHex), onAccent = HiveTheme.ui(HiveTheme.onAccentHex), alert = HiveTheme.ui(HiveTheme.alertHex)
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
    static func font(_ size: CGFloat, _ weight: UIFont.Weight = .regular) -> UIFont {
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
        web.scrollView.delegate = self; web.scrollView.bouncesZoom = false; web.scrollView.minimumZoomScale = 1.0; web.scrollView.maximumZoomScale = 1.0
        for v in [bar, web, pairOverlay] { v.translatesAutoresizingMaskIntoConstraints = false; view.addSubview(v) }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            bar.topAnchor.constraint(equalTo: g.topAnchor), bar.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 16), bar.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            web.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 4), web.leadingAnchor.constraint(equalTo: view.leadingAnchor), web.trailingAnchor.constraint(equalTo: view.trailingAnchor), web.bottomAnchor.constraint(equalTo: g.bottomAnchor),
            pairOverlay.topAnchor.constraint(equalTo: bar.bottomAnchor, constant: 4), pairOverlay.leadingAnchor.constraint(equalTo: view.leadingAnchor), pairOverlay.trailingAnchor.constraint(equalTo: view.trailingAnchor), pairOverlay.bottomAnchor.constraint(equalTo: g.bottomAnchor),
        ])
        NotificationCenter.default.addObserver(forName: Link.changed, object: nil, queue: .main) { [weak self] _ in self?.refresh() }
        for n in [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification, UIResponder.keyboardWillShowNotification, UIResponder.keyboardDidShowNotification, UIResponder.keyboardWillHideNotification] {
            NotificationCenter.default.addObserver(forName: n, object: nil, queue: .main) { [weak self] _ in self?.syncWebViewport() }
        }
        refresh()
    }

    func syncWebViewport() {
        guard isViewLoaded else { return }
        if web.scrollView.contentOffset != .zero, !web.scrollView.isDragging, !web.scrollView.isDecelerating {
            web.scrollView.setContentOffset(.zero, animated: false)
        }
        web.evaluateJavaScript("window.__hiveSyncViewport?.()", completionHandler: nil)
    }
}
