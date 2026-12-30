import Foundation
import UIKit
import WebKit

extension Dashboard {
    func refresh() {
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
        syncWebViewport()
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

    public func viewForZooming(in scrollView: UIScrollView) -> UIView? { nil }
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
