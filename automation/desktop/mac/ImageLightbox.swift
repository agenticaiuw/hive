import AppKit
import Foundation
import SwiftUI

enum ImageLightboxMath {
    static func nativePointSize(of image: NSImage, backingScale: CGFloat = 2.0) -> CGSize {
        let scale = max(1.0, backingScale)
        var maxPxW = 0, maxPxH = 0
        for rep in image.representations where rep.pixelsWide > 0 && rep.pixelsHigh > 0 {
            if rep.pixelsWide * rep.pixelsHigh > maxPxW * maxPxH {
                maxPxW = rep.pixelsWide
                maxPxH = rep.pixelsHigh
            }
        }
        if maxPxW > 1 && maxPxH > 1 {
            return CGSize(width: CGFloat(maxPxW) / scale, height: CGFloat(maxPxH) / scale)
        }
        let s = image.size
        return s.width > 1 && s.height > 1 ? s : CGSize(width: 800, height: 600)
    }

    static func fitMetrics(nativeSize: CGSize, viewport: CGSize, maxRatio: CGFloat = 0.88) -> (fitSize: CGSize, nativeZoom: CGFloat, maxZoom: CGFloat) {
        let nw = max(1, nativeSize.width), nh = max(1, nativeSize.height)
        let maxW = max(240, viewport.width * maxRatio), maxH = max(200, viewport.height * maxRatio)
        let fitScale = min(1.0, min(maxW / nw, maxH / nh))
        let fitSize = CGSize(width: max(60, floor(nw * fitScale)), height: max(60, floor(nh * fitScale)))
        let trueNativeZoom = nw / max(1, fitSize.width)
        let nativeZoom = max(2.0, min(6.0, trueNativeZoom > 1.05 ? trueNativeZoom : 2.0))
        let maxZoom = max(6.0, max(trueNativeZoom * 2.5, nativeZoom * 2.0))
        return (fitSize, nativeZoom, maxZoom)
    }

    static func clampPan(_ pan: CGPoint, zoom: CGFloat, fitSize: CGSize, viewport: CGSize) -> CGPoint {
        guard zoom > 1.001 else { return .zero }
        let sw = fitSize.width * zoom, sh = fitSize.height * zoom
        let maxX = max(0, (sw - viewport.width) / 2 + 40)
        let maxY = max(0, (sh - viewport.height) / 2 + 40)
        return CGPoint(
            x: sw <= viewport.width ? 0 : min(maxX, max(-maxX, pan.x)),
            y: sh <= viewport.height ? 0 : min(maxY, max(-maxY, pan.y))
        )
    }

    static func zoomAt(
        zoom: CGFloat,
        pan: CGPoint,
        nextZoom rawNext: CGFloat,
        cursor: CGPoint,
        viewport: CGSize,
        fitSize: CGSize,
        maxZoom: CGFloat
    ) -> (zoom: CGFloat, pan: CGPoint) {
        let nextZoom = min(maxZoom, max(1.0, rawNext))
        guard nextZoom > 1.001 else { return (1.0, .zero) }
        let dx = cursor.x - viewport.width / 2
        let dy = cursor.y - viewport.height / 2
        let ratio = nextZoom / max(0.001, zoom)
        let rawPan = CGPoint(x: dx - (dx - pan.x) * ratio, y: dy - (dy - pan.y) * ratio)
        return (nextZoom, clampPan(rawPan, zoom: nextZoom, fitSize: fitSize, viewport: viewport))
    }

    static func displayPercent(zoom: CGFloat, fitSize: CGSize, nativeSize: CGSize) -> Int {
        let scale = (fitSize.width * zoom) / max(1, nativeSize.width)
        return max(1, Int(round(scale * 100)))
    }
}

struct LightboxItem: Equatable {
    let source: String
    let title: String
    var image: NSImage? = nil
    var localURL: URL? = nil
    static func == (lhs: LightboxItem, rhs: LightboxItem) -> Bool { lhs.source == rhs.source && lhs.title == rhs.title }
}

@MainActor final class ImageLightboxPanel {
    static let shared = ImageLightboxPanel()
    var isVisible: Bool { panel?.isVisible == true }
    private var panel: LightboxWindow?
    private var activeCanvas: ZoomCanvasView?
    private var activePillHost: FirstClickHostingView<ZoomPillView>?
    private var activeNavHosts: [NSView] = []
    private var gallery: [LightboxItem] = []
    private var galleryIndex = 0
    private var onCommentItem: ((LightboxItem) -> Void)?
    private var loadTask: Task<Void, Never>?
    private var localClickMon: Any?
    private var globalClickMon: Any?

    private final class LightboxWindow: NSPanel {
        var onClose: () -> Void = {}
        var onKeyAction: (NSEvent) -> Bool = { _ in false }
        override var canBecomeKey: Bool { true }
        override func cancelOperation(_ sender: Any?) { onClose() }
        override func resignKey() { super.resignKey(); onClose() }
        override func keyDown(with event: NSEvent) {
            if event.keyCode == 53 { onClose(); return }
            if onKeyAction(event) { return }
            super.keyDown(with: event)
        }
    }

    private final class ZoomCanvasView: NSView {
        private(set) var image: NSImage
        private(set) var nativeSize: CGSize
        private(set) var fitSize: CGSize
        private(set) var nativeZoom: CGFloat
        private(set) var maxZoom: CGFloat
        var onClose: () -> Void = {}
        var onStep: (Int) -> Void = { _ in }
        var hasMultiple: () -> Bool = { false }
        var onStateChange: (CGFloat) -> Void = { _ in }
        var isInsideControl: (CGPoint) -> Bool = { _ in false }

        private(set) var zoom: CGFloat = 1.0
        private(set) var pan: CGPoint = .zero
        private var animTimer: Timer?
        private var dragStart: CGPoint?
        private var startPan: CGPoint = .zero
        private var dragMoved = false
        private var trackArea: NSTrackingArea?

        override var isFlipped: Bool { true }
        override var acceptsFirstResponder: Bool { true }
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

        init(frame: NSRect, image: NSImage, backingScale: CGFloat) {
            self.image = image
            let native = ImageLightboxMath.nativePointSize(of: image, backingScale: backingScale)
            let metrics = ImageLightboxMath.fitMetrics(nativeSize: native, viewport: frame.size)
            self.nativeSize = native
            self.fitSize = metrics.fitSize
            self.nativeZoom = metrics.nativeZoom
            self.maxZoom = metrics.maxZoom
            super.init(frame: frame)
            wantsLayer = true
        }
        required init?(coder: NSCoder) { fatalError("unused") }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let t = trackArea { removeTrackingArea(t) }
            let area = NSTrackingArea(rect: bounds, options: [.mouseMoved, .activeAlways, .inVisibleRect], owner: self, userInfo: nil)
            addTrackingArea(area)
            trackArea = area
        }

        private var imageRect: CGRect {
            let w = fitSize.width * zoom, h = fitSize.height * zoom
            return CGRect(x: bounds.midX + pan.x - w / 2, y: bounds.midY + pan.y - h / 2, width: w, height: h)
        }

        func setImage(_ next: NSImage, backingScale: CGFloat) {
            stopAnim()
            image = next
            let native = ImageLightboxMath.nativePointSize(of: next, backingScale: backingScale)
            let metrics = ImageLightboxMath.fitMetrics(nativeSize: native, viewport: bounds.size)
            nativeSize = native; fitSize = metrics.fitSize; nativeZoom = metrics.nativeZoom; maxZoom = metrics.maxZoom
            zoom = 1.0; pan = .zero; needsDisplay = true; onStateChange(zoom)
        }

        private func updateCursor(at pt: CGPoint) {
            if dragStart != nil && zoom > 1.01 {
                NSCursor.closedHand.set()
            } else if imageRect.contains(pt) && !isInsideControl(pt) {
                (zoom > 1.01 ? NSCursor.openHand : NSCursor.pointingHand).set()
            } else {
                NSCursor.arrow.set()
            }
        }

        override func draw(_ dirtyRect: NSRect) {
            NSColor(red: 0.04, green: 0.045, blue: 0.06, alpha: 0.80).setFill()
            bounds.fill()

            let rect = imageRect
            let radius: CGFloat = zoom <= 1.05 ? 12 : 4
            NSGraphicsContext.saveGraphicsState()
            if zoom <= 1.05 {
                let sh = NSShadow()
                sh.shadowColor = NSColor.black.withAlphaComponent(0.68)
                sh.shadowBlurRadius = 32
                sh.shadowOffset = NSSize(width: 0, height: -12)
                sh.set()
                let bgPath = NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius)
                NSColor(red: 0.06, green: 0.065, blue: 0.08, alpha: 1).setFill()
                bgPath.fill()
            }
            NSGraphicsContext.restoreGraphicsState()

            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current?.imageInterpolation = .high
            let clipPath = NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius)
            clipPath.addClip()
            image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1.0, respectFlipped: true, hints: [.interpolation: NSNumber(value: NSImageInterpolation.high.rawValue)])
            NSGraphicsContext.restoreGraphicsState()
        }

        private func stopAnim() {
            animTimer?.invalidate()
            animTimer = nil
        }

        override func viewWillMove(toWindow newWindow: NSWindow?) {
            if newWindow == nil { stopAnim() }
            super.viewWillMove(toWindow: newWindow)
        }

        private func apply(zoom nextZoom: CGFloat, pan nextPan: CGPoint) {
            stopAnim()
            zoom = nextZoom
            pan = nextPan
            needsDisplay = true
            onStateChange(zoom)
        }

        private func animateTo(zoom targetZoom: CGFloat, pan targetPan: CGPoint) {
            stopAnim()
            let startZ = zoom, startP = pan
            if abs(targetZoom - startZ) < 0.005 && hypot(targetPan.x - startP.x, targetPan.y - startP.y) < 0.5 {
                apply(zoom: targetZoom, pan: targetPan)
                return
            }
            let started = CACurrentMediaTime(), duration: CFTimeInterval = 0.14
            animTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { [weak self] t in
                guard let self else { t.invalidate(); return }
                let raw = min(1.0, (CACurrentMediaTime() - started) / duration)
                let ease = 1.0 - pow(1.0 - raw, 3.0)
                self.zoom = startZ + (targetZoom - startZ) * CGFloat(ease)
                self.pan = CGPoint(x: startP.x + (targetPan.x - startP.x) * CGFloat(ease), y: startP.y + (targetPan.y - startP.y) * CGFloat(ease))
                self.needsDisplay = true
                self.onStateChange(self.zoom)
                if raw >= 1.0 {
                    t.invalidate()
                    self.animTimer = nil
                    self.zoom = targetZoom
                    self.pan = targetPan
                    self.needsDisplay = true
                    self.onStateChange(self.zoom)
                }
            }
        }

        func zoomBy(factor: CGFloat, around point: CGPoint? = nil, animated: Bool = false) {
            let anchor = point ?? CGPoint(x: bounds.midX, y: bounds.midY)
            let res = ImageLightboxMath.zoomAt(zoom: zoom, pan: pan, nextZoom: zoom * factor, cursor: anchor, viewport: bounds.size, fitSize: fitSize, maxZoom: maxZoom)
            if animated { animateTo(zoom: res.zoom, pan: res.pan) } else { apply(zoom: res.zoom, pan: res.pan) }
        }

        func resetFit(animated: Bool = true) {
            if animated { animateTo(zoom: 1.0, pan: .zero) } else { apply(zoom: 1.0, pan: .zero) }
        }

        func toggleNativeDetail(around point: CGPoint? = nil) {
            if zoom > 1.05 {
                resetFit(animated: true)
            } else {
                let anchor = point ?? CGPoint(x: bounds.midX, y: bounds.midY)
                let res = ImageLightboxMath.zoomAt(zoom: zoom, pan: pan, nextZoom: nativeZoom, cursor: anchor, viewport: bounds.size, fitSize: fitSize, maxZoom: maxZoom)
                animateTo(zoom: res.zoom, pan: res.pan)
            }
        }

        func panBy(dx: CGFloat, dy: CGFloat) {
            guard zoom > 1.01 else { return }
            let next = ImageLightboxMath.clampPan(CGPoint(x: pan.x + dx, y: pan.y + dy), zoom: zoom, fitSize: fitSize, viewport: bounds.size)
            apply(zoom: zoom, pan: next)
        }

        func handleKey(_ event: NSEvent) -> Bool {
            switch event.keyCode {
            case 123: if zoom <= 1.01 && hasMultiple() { onStep(-1) } else { panBy(dx: 84, dy: 0) }; return true
            case 124: if zoom <= 1.01 && hasMultiple() { onStep(1) } else { panBy(dx: -84, dy: 0) }; return true
            case 125: panBy(dx: 0, dy: -84); return true
            case 126: panBy(dx: 0, dy: 84); return true
            default: break
            }
            guard let ch = event.charactersIgnoringModifiers?.lowercased() else { return false }
            switch ch {
            case "+", "=": zoomBy(factor: 1.35, animated: true); return true
            case "-", "_": zoomBy(factor: 1.0 / 1.35, animated: true); return true
            case "0": resetFit(animated: true); return true
            case "1": toggleNativeDetail(); return true
            default: return false
            }
        }

        override func mouseMoved(with event: NSEvent) {
            updateCursor(at: convert(event.locationInWindow, from: nil))
        }

        override func mouseDown(with event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            if isInsideControl(pt) { return }
            if !imageRect.contains(pt) {
                onClose()
                return
            }
            dragStart = pt
            startPan = pan
            dragMoved = false
            updateCursor(at: pt)
        }

        override func mouseDragged(with event: NSEvent) {
            guard let start = dragStart else { return }
            let pt = convert(event.locationInWindow, from: nil)
            let dx = pt.x - start.x, dy = pt.y - start.y
            if hypot(dx, dy) > 4 { dragMoved = true }
            if zoom > 1.01 {
                let next = ImageLightboxMath.clampPan(CGPoint(x: startPan.x + dx, y: startPan.y + dy), zoom: zoom, fitSize: fitSize, viewport: bounds.size)
                apply(zoom: zoom, pan: next)
            }
        }

        override func mouseUp(with event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            let wasClick = dragStart != nil && !dragMoved
            dragStart = nil
            dragMoved = false
            if wasClick && imageRect.contains(pt) {
                toggleNativeDetail(around: pt)
            }
            updateCursor(at: pt)
        }

        override func magnify(with event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            let factor = max(0.5, min(2.0, 1.0 + event.magnification))
            zoomBy(factor: factor, around: pt)
        }

        override func scrollWheel(with event: NSEvent) {
            let pt = convert(event.locationInWindow, from: nil)
            let modZoom = event.modifierFlags.contains(.command) || event.modifierFlags.contains(.option) || event.modifierFlags.contains(.control)
            if !event.hasPreciseScrollingDeltas || modZoom {
                let raw = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY * 0.012 : event.scrollingDeltaY * 0.09
                let dir = event.isDirectionInvertedFromDevice ? -raw : raw
                guard abs(dir) > 0.001 else { return }
                zoomBy(factor: exp(min(0.4, max(-0.4, dir))), around: pt)
                return
            }
            if zoom > 1.02 {
                panBy(dx: event.scrollingDeltaX, dy: event.scrollingDeltaY)
            } else {
                let dir = event.isDirectionInvertedFromDevice ? -event.scrollingDeltaY : event.scrollingDeltaY
                if abs(dir) > 0.4 {
                    zoomBy(factor: exp(min(0.35, max(-0.35, dir * 0.01))), around: pt)
                }
            }
        }
    }

    private struct NavChevronView: View {
        let systemName: String, help: String, action: () -> Void
        var body: some View {
            Button(action: action) {
                Image(systemName: systemName).font(.system(size: 14, weight: .semibold)).foregroundStyle(Ink.text)
                    .frame(width: 38, height: 38)
                    .background(Ink.card.opacity(0.88), in: Circle())
                    .overlay(Circle().strokeBorder(Ink.strong))
                    .shadow(color: .black.opacity(0.45), radius: 12, y: 4)
            }.buttonStyle(HandPlain()).handCursor().help(help).preferredColorScheme(.dark)
        }
    }

    private struct ZoomPillView: View {
        let zoom: CGFloat
        let fitSize: CGSize
        let nativeSize: CGSize
        let nativeZoom: CGFloat
        let maxZoom: CGFloat
        let galleryPosition: Int
        let galleryCount: Int
        let onZoomOut: () -> Void
        let onZoomIn: () -> Void
        let onResetFit: () -> Void
        let onToggleNative: () -> Void
        var onComment: (() -> Void)? = nil

        var body: some View {
            let atFit = zoom <= 1.02
            let atNative = abs(zoom - nativeZoom) < 0.08
            let pct = ImageLightboxMath.displayPercent(zoom: zoom, fitSize: fitSize, nativeSize: nativeSize)
            HStack(spacing: 2) {
                if galleryCount > 1 {
                    Text("\(galleryPosition + 1) / \(galleryCount)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.muted).padding(.horizontal, 8)
                    Rectangle().fill(Ink.line).frame(width: 1, height: 14).padding(.trailing, 4)
                }
                Button(action: onZoomOut) {
                    Image(systemName: "minus").font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(atFit ? Ink.faint : Ink.text)
                        .frame(width: 28, height: 28).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().disabled(atFit).help("Zoom out (-)")

                Button(action: atFit ? onToggleNative : onResetFit) {
                    Text(atFit ? "Fit" : "\(pct)%").font(Ink.metaFont(.medium).monospacedDigit())
                        .foregroundStyle(Ink.text)
                        .frame(minWidth: 44, minHeight: 28).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help(atFit ? "Zoom to 1:1 (1)" : "Reset to fit (0)")

                Button(action: onZoomIn) {
                    Image(systemName: "plus").font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(zoom >= maxZoom - 0.02 ? Ink.faint : Ink.text)
                        .frame(width: 28, height: 28).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().disabled(zoom >= maxZoom - 0.02).help("Zoom in (+)")

                Rectangle().fill(Ink.line).frame(width: 1, height: 14).padding(.horizontal, 4)

                let isScaledDown = (nativeSize.width / max(1, fitSize.width)) > 1.05
                Button(action: onToggleNative) {
                    Text(isScaledDown ? "1:1" : "2×").font(Ink.metaFont(.medium).monospacedDigit())
                        .foregroundStyle(atNative ? Ink.honey : Ink.muted)
                        .padding(.horizontal, 8).frame(height: 26)
                        .background(atNative ? Ink.honeyBg : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                        .contentShape(RoundedRectangle(cornerRadius: 6))
                }.buttonStyle(HandPlain()).handCursor().help(isScaledDown ? "Toggle 1:1 native detail (1)" : "Toggle 2× zoom (1)")
                if let onComment {
                    Rectangle().fill(Ink.line).frame(width: 1, height: 14).padding(.horizontal, 4)
                    Button(action: onComment) {
                        Text("Comment").font(Ink.metaFont(.medium))
                            .foregroundStyle(Ink.honey)
                            .padding(.horizontal, 9).frame(height: 26)
                            .contentShape(RoundedRectangle(cornerRadius: 6))
                    }.buttonStyle(HandPlain()).handCursor().help("Comment on this image")
                }
            }
            .padding(.horizontal, 6).frame(height: 36)
            .background(Ink.card.opacity(0.92), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Ink.strong))
            .shadow(color: .black.opacity(0.45), radius: 14, y: 6)
            .preferredColorScheme(.dark)
        }
    }

    private func refreshPill() {
        guard let canvas = activeCanvas, let pillHost = activePillHost else { return }
        pillHost.rootView = ZoomPillView(
            zoom: canvas.zoom, fitSize: canvas.fitSize, nativeSize: canvas.nativeSize,
            nativeZoom: canvas.nativeZoom, maxZoom: canvas.maxZoom,
            galleryPosition: galleryIndex, galleryCount: gallery.count,
            onZoomOut: { [weak canvas] in canvas?.zoomBy(factor: 1.0 / 1.35, animated: true) },
            onZoomIn: { [weak canvas] in canvas?.zoomBy(factor: 1.35, animated: true) },
            onResetFit: { [weak canvas] in canvas?.resetFit(animated: true) },
            onToggleNative: { [weak canvas] in canvas?.toggleNativeDetail() },
            onComment: onCommentItem == nil ? nil : { [weak self] in
                guard let self, self.gallery.indices.contains(self.galleryIndex) else { return }
                let item = self.gallery[self.galleryIndex], cb = self.onCommentItem
                self.close()
                cb?(item)
            }
        )
    }

    func step(_ delta: Int) {
        guard gallery.count > 1, let canvas = activeCanvas else { return }
        galleryIndex = (galleryIndex + (delta > 0 ? 1 : -1) + gallery.count) % gallery.count
        let item = gallery[galleryIndex], scale = panel?.screen?.backingScaleFactor ?? 2.0
        loadTask?.cancel()
        if let cached = item.image { canvas.setImage(cached, backingScale: scale); refreshPill(); return }
        loadTask = Task { @MainActor in
            if let img = await Self.fetchImage(item.source) {
                if self.gallery.indices.contains(self.galleryIndex), self.gallery[self.galleryIndex].source == item.source {
                    self.gallery[self.galleryIndex].image = img
                    canvas.setImage(img, backingScale: scale); self.refreshPill()
                }
            }
        }
    }

    func show(image: NSImage, title: String, localURL: URL?, items: [LightboxItem] = [], startIndex: Int = 0, onComment: ((LightboxItem) -> Void)? = nil) {
        close()
        onCommentItem = onComment
        let seed = LightboxItem(source: localURL?.path ?? title, title: title, image: image, localURL: localURL)
        if items.count > 1 {
            gallery = items
            galleryIndex = min(max(0, startIndex), items.count - 1)
            if gallery[galleryIndex].image == nil { gallery[galleryIndex].image = image }
        } else { gallery = [seed]; galleryIndex = 0 }
        let screen = NSApp.keyWindow?.screen ?? NSScreen.main
        let fullBounds = screen?.frame ?? NSRect(x: 0, y: 0, width: 1200, height: 800)
        let backingScale = screen?.backingScaleFactor ?? 2.0
        let p = LightboxWindow(contentRect: fullBounds, styleMask: [.borderless], backing: .buffered, defer: false)
        p.isFloatingPanel = true; p.level = .floating; p.isOpaque = false; p.backgroundColor = .clear
        p.hasShadow = false; p.isMovableByWindowBackground = false; p.collectionBehavior = [.moveToActiveSpace, .fullScreenAuxiliary]
        p.onClose = { [weak self] in self?.close() }

        let canvas = ZoomCanvasView(frame: NSRect(origin: .zero, size: fullBounds.size), image: image, backingScale: backingScale)
        canvas.onClose = { [weak self] in self?.close() }
        canvas.onStep = { [weak self] d in self?.step(d) }
        canvas.hasMultiple = { [weak self] in (self?.gallery.count ?? 0) > 1 }
        p.onKeyAction = { [weak canvas] ev in canvas?.handleKey(ev) ?? false }

        let pillHost = FirstClickHostingView(rootView: ZoomPillView(
            zoom: 1.0, fitSize: canvas.fitSize, nativeSize: canvas.nativeSize,
            nativeZoom: canvas.nativeZoom, maxZoom: canvas.maxZoom,
            galleryPosition: galleryIndex, galleryCount: gallery.count,
            onZoomOut: {}, onZoomIn: {}, onResetFit: {}, onToggleNative: {}
        ))
        pillHost.translatesAutoresizingMaskIntoConstraints = false
        canvas.addSubview(pillHost)
        NSLayoutConstraint.activate([
            pillHost.centerXAnchor.constraint(equalTo: canvas.centerXAnchor),
            pillHost.bottomAnchor.constraint(equalTo: canvas.bottomAnchor, constant: -24),
        ])
        activeNavHosts.removeAll()
        if gallery.count > 1 {
            let prev = FirstClickHostingView(rootView: NavChevronView(systemName: "chevron.left", help: "Previous image (←)") { [weak self] in self?.step(-1) })
            let next = FirstClickHostingView(rootView: NavChevronView(systemName: "chevron.right", help: "Next image (→)") { [weak self] in self?.step(1) })
            prev.translatesAutoresizingMaskIntoConstraints = false; next.translatesAutoresizingMaskIntoConstraints = false
            canvas.addSubview(prev); canvas.addSubview(next)
            NSLayoutConstraint.activate([
                prev.leadingAnchor.constraint(equalTo: canvas.leadingAnchor, constant: 20), prev.centerYAnchor.constraint(equalTo: canvas.centerYAnchor),
                next.trailingAnchor.constraint(equalTo: canvas.trailingAnchor, constant: -20), next.centerYAnchor.constraint(equalTo: canvas.centerYAnchor),
            ])
            activeNavHosts = [prev, next]
        }
        canvas.isInsideControl = { [weak pillHost, weak self] pt in
            if let f = pillHost?.frame, f.insetBy(dx: -6, dy: -6).contains(pt) { return true }
            return (self?.activeNavHosts ?? []).contains { $0.frame.insetBy(dx: -6, dy: -6).contains(pt) }
        }
        activeCanvas = canvas; activePillHost = pillHost
        canvas.onStateChange = { [weak self] _ in self?.refreshPill() }
        refreshPill()

        p.contentView = canvas
        panel = p
        p.makeKeyAndOrderFront(nil)
        p.makeFirstResponder(canvas)

        localClickMon = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self, weak p] ev in
            guard let self, let p, p.isVisible else { return ev }
            if ev.window !== p { self.close(); return nil }
            return ev
        }
        globalClickMon = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self, weak p] _ in
            guard let self, let p, p.isVisible else { return }
            if !p.frame.contains(NSEvent.mouseLocation) { Task { @MainActor in self.close() } }
        }
    }

    private static func fetchImage(_ rawSource: String) async -> NSImage? {
        let resolved = OutcomeImageSource.resolve(rawSource)
        var data: Data?
        if let loc = resolved.localURL {
            data = await Task.detached(priority: .userInitiated, operation: { try? Data(contentsOf: loc) }).value
            if data == nil && resolved.apiPath == nil && loc.deletingLastPathComponent().lastPathComponent == "files" {
                let nm = loc.lastPathComponent
                let api = nm.split(separator: "-", maxSplits: 1).first.flatMap { Int($0) }.map { "/api/files/\($0)" } ?? "/api/files/\(nm)"
                data = await IdeStore.shared.apiData("GET", api.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? api)
            }
        }
        if data == nil, let api = resolved.apiPath {
            let encApi = api.contains("%") ? api : (api.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? api)
            data = await IdeStore.shared.apiData("GET", encApi)
            if data == nil, let n = IdeStore.shared.node, let u = IdeStore.serverFileURL(for: api, base: n.base, token: n.token),
               let (d, r) = try? await URLSession.shared.data(from: u), (r as? HTTPURLResponse)?.statusCode == 200 { data = d }
        }
        if data == nil, let remote = resolved.remoteURL, let (d, r) = try? await URLSession.shared.data(from: remote), (r as? HTTPURLResponse)?.statusCode == 200 { data = d }
        return data.flatMap { NSImage(data: $0) }
    }

    func openSource(_ rawSource: String, title: String = "") {
        let resolved = OutcomeImageSource.resolve(rawSource), displayTitle = title.isEmpty ? resolved.displayName : title
        Task { @MainActor in if let img = await Self.fetchImage(rawSource) { self.show(image: img, title: displayTitle, localURL: resolved.localURL) } }
    }

    func close() {
        loadTask?.cancel(); loadTask = nil
        if let m = localClickMon { NSEvent.removeMonitor(m); localClickMon = nil }
        if let m = globalClickMon { NSEvent.removeMonitor(m); globalClickMon = nil }
        panel?.onClose = {}; panel?.onKeyAction = { _ in false }; panel?.orderOut(nil)
        panel = nil; activeCanvas = nil; activePillHost = nil; activeNavHosts.removeAll(); gallery.removeAll(); galleryIndex = 0; onCommentItem = nil
    }
}
