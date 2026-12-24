import AppKit
import CoreImage
import CoreImage.CIFilterBuiltins
import SwiftUI

enum QrCodeGenerator {
    private static let context = CIContext()
    static func cgImage(for text: String) -> CGImage? {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else { return nil }
        let f = CIFilter.qrCodeGenerator(); f.message = data; f.correctionLevel = "M"
        return f.outputImage.flatMap { context.createCGImage($0, from: $0.extent) }
    }
}

struct QrCodeImage: View {
    let text: String
    var size: CGFloat = 220
    var body: some View {
        Group {
            if let cg = QrCodeGenerator.cgImage(for: text) { Image(decorative: cg, scale: 1).interpolation(.none).resizable().scaledToFit() }
            else { ProgressView().controlSize(.regular).tint(Ink.muted) }
        }.frame(width: size, height: size).padding(16).background(Color.white, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

struct QrPairingModal: View {
    @ObservedObject var s: IdeStore
    let onDismiss: () -> Void
    @State private var copied = false
    var body: some View {
        ModalBackdrop(onDismiss: onDismiss) {
            VStack(spacing: 0) {
                HStack(spacing: 10) { Text("Pair iPhone").font(inter(15, .semibold)).foregroundStyle(Ink.text); Spacer(); Button("Done", action: onDismiss).buttonStyle(Pill()) }.padding(.horizontal, 18).padding(.vertical, 12).background(Ink.card)
                Hair()
                VStack(spacing: 16) {
                    QrCodeImage(text: s.pairTicket, size: 220)
                    Text("Scan with Hive on iPhone").font(inter(13.5, .medium)).foregroundStyle(Ink.muted)
                    HStack(spacing: 8) {
                        Button(copied ? "Copied" : "Copy link") { s.copyPairTicket(); copied = true; DispatchQueue.main.asyncAfter(deadline: .now() + 1.8) { copied = false } }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                        Button("New code") { s.loadPairTicket(rotate: true) }.buttonStyle(Pill())
                    }
                }.padding(24)
            }.frame(width: 340).background(Ink.bg)
        }
    }
}
