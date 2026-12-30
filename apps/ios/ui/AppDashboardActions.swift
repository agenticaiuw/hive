import Foundation
import SwiftUI
import UIKit
import WebKit

extension Dashboard {
    @objc func onTapStatus() { promptConnect() }

    private func clipboardTicket() -> String? {
        guard UIPasteboard.general.hasStrings,
              let clip = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines),
              let t = Pairing.parseTicket(clip), Pairing.isUsableURL(t.url) else { return nil }
        if !t.code.isEmpty || Link.shared.hasPreservedToken { return clip }
        return nil
    }

    func presentQRScanner() {
        guard presentedViewController == nil else { return }
        let scanner = QrScannerViewController(
            onScanned: { [weak self] t in self?.dismiss(animated: true) { Link.shared.pair(ticket: t) } },
            onPasteFallback: { [weak self] in self?.dismiss(animated: true) { self?.pasteOrPromptLink() } }
        )
        scanner.modalPresentationStyle = .fullScreen; present(scanner, animated: true)
    }

    func pasteOrPromptLink() { if let clip = clipboardTicket() { Link.shared.pair(ticket: clip) } else { promptConnect() } }

    func promptConnect() {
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
    func updateHive(reinstall: Bool = false) {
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

    func showPhoneControlSheet() {
        presentSheet(PhoneControlSheet(onStart: { [weak self] in
            self?.dismiss(animated: true) { Link.shared.requestPhoneControl() }
        }, onDismiss: { [weak self] in self?.dismiss(animated: true) }))
    }
#else
    func showEditionSheet() {
        presentSheet(AppStoreEditionSheet(
            onOpenSafariSettings: { [weak self] in self?.dismiss(animated: true) { self?.showSafariExtension() } },
            onOpenVoiceMenu: { [weak self] in self?.dismiss(animated: true) { self?.showVoiceMenu() } },
            onDismiss: { [weak self] in self?.dismiss(animated: true) }
        ))
    }
#endif

    // The extension ships inside this app; iOS only lets people switch it on in Settings → Apps → Safari → Extensions.
    func showSafariExtension() {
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

    func showVoiceMenu() {
        presentSheet(VoiceWakeWordSheet(
            onOpenVocalShortcuts: { [weak self] in self?.dismiss(animated: true) { self?.openVocalShortcutsSettings() } },
            onDownloadModel: { [weak self] in self?.triggerLocalVoiceDownload() },
            onToggleContinuous: { [weak self] enable in WakeWordListener.shared.setEnabled(enable) { err in if let err { self?.showNotice("Voice permission", err) }; self?.refresh() } },
            onDismiss: { [weak self] in self?.dismiss(animated: true) }
        ))
    }

    func pushNativeVoiceState() { web.evaluateJavaScript("window.__hiveSetNativeVoice?.(\(LocalSpeechModel.shared.jsPayload()))", completionHandler: nil) }

    func pushIOSAppInfo() {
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

    func showNotice(_ title: String, _ message: String) {
        guard presentedViewController == nil else { return }
        let a = UIAlertController(title: title, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default)); present(a, animated: true)
    }
}
