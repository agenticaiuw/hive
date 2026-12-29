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
