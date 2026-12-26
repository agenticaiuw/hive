import AppKit
import Foundation
import SwiftUI
import WebKit

enum FileViewerKind: String, Equatable {
    case markdown, code, text, pdf, html, image, binary
}

struct FileViewerTarget: Equatable {
    let raw: String
    let path: String
    let name: String
    let ext: String
    let anchor: String
    let isServerApiFile: Bool
    let kind: FileViewerKind

    var parentDir: String? {
        guard !isServerApiFile else { return nil }
        let dir = (path as NSString).deletingLastPathComponent
        return dir.isEmpty ? nil : dir
    }

    static func classifyKind(ext rawExt: String, bytes: Data? = nil) -> FileViewerKind {
        let ext = rawExt.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch ext {
        case "md", "markdown", "mdx": return .markdown
        case "png", "jpg", "jpeg", "webp", "gif", "svg", "heic", "bmp", "ico", "avif": return .image
        case "pdf": return .pdf
        case "html", "htm": return .html
        case "rs", "swift", "ts", "tsx", "js", "jsx", "mjs", "cjs", "svelte", "py", "sql", "json", "toml",
             "yaml", "yml", "css", "scss", "sh", "zsh", "bash", "go", "java", "kt", "c", "h", "cpp", "hpp",
             "xml", "graphql", "csv", "tsv", "rb", "php", "lua", "zig", "nix", "dockerfile", "makefile":
            return .code
        case "txt", "log", "ini", "cfg", "conf", "gitignore", "editorconfig", "lock":
            return .text
        default:
            if let bytes {
                let sample = bytes.prefix(4096)
                if !sample.contains(0), String(data: sample, encoding: .utf8) != nil {
                    return .text
                }
                return .binary
            }
            return ext.isEmpty ? .text : .binary
        }
    }

    static func formatBytes(_ size: Int) -> String {
        if size < 1024 { return "\(max(0, size)) B" }
        let kb = Double(size) / 1024.0
        if kb < 1024.0 { return kb < 10 ? String(format: "%.1f KB", kb) : "\(Int(round(kb))) KB" }
        let mb = kb / 1024.0
        return String(format: "%.1f MB", mb)
    }

    static func parse(_ rawInput: String, baseDir: String? = nil) -> FileViewerTarget? {
        var t = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.hasPrefix("<") && t.hasSuffix(">") && t.count > 2 {
            t = String(t.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !t.isEmpty else { return nil }
        let low = t.lowercased()
        if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:") || low.hasPrefix("/app/") {
            return nil
        }
        if low.hasPrefix("hive://") && !low.hasPrefix("hive:///") && !low.hasPrefix("hive://file?") {
            return nil
        }

        // Split fragment anchor (#L10-L20, #section)
        var body = t
        var anchor = ""
        if let hashIdx = t.firstIndex(of: "#") {
            body = String(t[..<hashIdx])
            anchor = String(t[t.index(after: hashIdx)...])
        }

        var isApiFile = false
        var cleanPath = ""

        if low.hasPrefix("/api/files/") || low.hasPrefix("api/files/") {
            isApiFile = true
            let qFree = body.split(separator: "?", maxSplits: 1).first.map(String.init) ?? body
            cleanPath = qFree.hasPrefix("/") ? qFree : "/\(qFree)"
        } else if low.hasPrefix("hive://file?") {
            let extracted = URLComponents(string: t)?.queryItems?.first(where: { $0.name == "path" })?.value
                ?? body.split(separator: "?", maxSplits: 1).dropFirst().first
                    .flatMap { String($0).split(separator: "&").first(where: { $0.hasPrefix("path=") }) }
                    .map { let v = String($0.dropFirst(5)); return v.removingPercentEncoding ?? v }
            guard let p = extracted?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty else { return nil }
            cleanPath = (p as NSString).expandingTildeInPath
        } else if low.hasPrefix("hive:///") {
            let rest = String(body.dropFirst("hive://".count))
            cleanPath = ((rest.removingPercentEncoding ?? rest) as NSString).expandingTildeInPath
        } else if low.hasPrefix("file://") {
            if let u = URL(string: body), u.isFileURL {
                cleanPath = u.path
            } else {
                var rest = String(body.dropFirst("file://".count))
                if rest.lowercased().hasPrefix("localhost/") { rest = String(rest.dropFirst("localhost".count)) }
                cleanPath = ((rest.removingPercentEncoding ?? rest) as NSString).expandingTildeInPath
            }
        } else if body.hasPrefix("~/") || ["/Users/", "/var/", "/opt/", "/home/", "/tmp/", "/private/"].contains(where: { body.hasPrefix($0) }) {
            cleanPath = ((body.removingPercentEncoding ?? body) as NSString).expandingTildeInPath
        } else if let baseDir, !baseDir.isEmpty, !body.isEmpty, !body.contains("://"), !body.hasPrefix("/") {
            let dec = body.removingPercentEncoding ?? body
            let joined = URL(fileURLWithPath: baseDir).appendingPathComponent(dec).standardized.path
            cleanPath = joined
        } else {
            return nil
        }

        guard !cleanPath.isEmpty else { return nil }
        let name = (cleanPath as NSString).lastPathComponent
        let ext = (name as NSString).pathExtension.lowercased()
        let kind = classifyKind(ext: ext)
        return FileViewerTarget(
            raw: t,
            path: cleanPath,
            name: name.isEmpty ? cleanPath : name,
            ext: ext,
            anchor: anchor,
            isServerApiFile: isApiFile,
            kind: kind
        )
    }
}

@MainActor final class FileViewerModel: ObservableObject {
    @Published var target: FileViewerTarget?
    @Published var history: [FileViewerTarget] = []
    @Published var loading = false
    @Published var error: String?
    @Published var resolvedPath = ""
    @Published var displayName = ""
    @Published var sourceLabel = ""
    @Published var fileSize = 0
    @Published var kind: FileViewerKind = .text
    @Published var content = ""
    @Published var truncated = false
    @Published var localURL: URL?
    @Published var remoteRawURL: URL?
    @Published var showRawMarkdown = false
    @Published var copied = false
    @Published var openingExternal = false

    private var loadSeq = 0
    private var loadTask: Task<Void, Never>?

    var parentDir: String? {
        if let t = target, !t.isServerApiFile {
            let p = resolvedPath.isEmpty ? t.path : resolvedPath
            let d = (p as NSString).deletingLastPathComponent
            return d.isEmpty ? nil : d
        }
        return nil
    }

    func reset() {
        loadTask?.cancel()
        loadSeq += 1
        history.removeAll()
        target = nil
        loading = false
        error = nil
    }

    func goBack() {
        guard let prev = history.popLast() else { return }
        load(target: prev, pushHistory: false)
    }

    func reload() {
        guard let target else { return }
        load(target: target, pushHistory: false)
    }

    func copyContent() {
        let text = content.isEmpty ? resolvedPath : content
        guard !text.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        copied = true
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            self.copied = false
        }
    }

    func copyPath() {
        let p = resolvedPath.isEmpty ? (target?.path ?? "") : resolvedPath
        guard !p.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(p, forType: .string)
        copied = true
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            self.copied = false
        }
    }

    func revealInFinder() {
        if let localURL, FileManager.default.fileExists(atPath: localURL.path) {
            NSWorkspace.shared.activateFileViewerSelecting([localURL])
        }
    }

    func openInExternalApp() {
        if let localURL, FileManager.default.fileExists(atPath: localURL.path) {
            NSWorkspace.shared.open(localURL)
            return
        }
        guard let rawURL = remoteRawURL, !openingExternal else { return }
        openingExternal = true
        let safeName = displayName.isEmpty ? "hive-file" : displayName.replacingOccurrences(of: "/", with: "_")
        Task {
            defer { Task { @MainActor in self.openingExternal = false } }
            do {
                let (data, resp) = try await URLSession.shared.data(from: rawURL)
                guard (resp as? HTTPURLResponse)?.statusCode == 200 else { return }
                let dir = FileManager.default.temporaryDirectory.appendingPathComponent("hive-preview", isDirectory: true)
                try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                let dest = dir.appendingPathComponent(safeName)
                try data.write(to: dest, options: .atomic)
                _ = await MainActor.run { NSWorkspace.shared.open(dest) }
            } catch {}
        }
    }

    func load(target next: FileViewerTarget, pushHistory: Bool = true) {
        if pushHistory, let cur = target, cur != next {
            history.append(cur)
            if history.count > 24 { history.removeFirst() }
        }
        loadTask?.cancel()
        loadSeq += 1
        let seq = loadSeq

        target = next
        displayName = next.name
        resolvedPath = next.path
        kind = next.kind
        sourceLabel = ""
        fileSize = 0
        content = ""
        truncated = false
        localURL = nil
        remoteRawURL = nil
        showRawMarkdown = false
        copied = false
        error = nil
        loading = true

        loadTask = Task {
            // 1. Check local Mac disk first for immediate zero-latency preview
            if !next.isServerApiFile {
                let locPath = next.path
                var isDir: ObjCBool = false
                if FileManager.default.fileExists(atPath: locPath, isDirectory: &isDir), !isDir.boolValue {
                    let result: (Data?, Int, String?) = await Task.detached(priority: .userInitiated) {
                        do {
                            let attrs = try FileManager.default.attributesOfItem(atPath: locPath)
                            let size = (attrs[.size] as? NSNumber)?.intValue ?? 0
                            let maxPreview = 1_500_000
                            let fh = try FileHandle(forReadingFrom: URL(fileURLWithPath: locPath))
                            defer { try? fh.close() }
                            let data = try fh.read(upToCount: maxPreview) ?? Data()
                            return (data, size, nil)
                        } catch {
                            return (nil, 0, error.localizedDescription)
                        }
                    }.value
                    guard !Task.isCancelled, seq == self.loadSeq else { return }
                    if let data = result.0 {
                        let detectedKind = FileViewerTarget.classifyKind(ext: next.ext, bytes: data)
                        if detectedKind == .image {
                            FileViewerPanel.shared.close()
                            ImageLightboxPanel.shared.openSource(next.raw)
                            return
                        }
                        self.localURL = URL(fileURLWithPath: locPath)
                        self.sourceLabel = "This Mac"
                        self.fileSize = result.1
                        self.kind = detectedKind
                        self.truncated = result.1 > data.count
                        if [.markdown, .code, .text].contains(detectedKind) {
                            self.content = String(data: data, encoding: .utf8) ?? String(decoding: data, as: UTF8.self)
                        }
                        self.loading = false
                        return
                    } else if let err = result.2 {
                        self.error = "Couldn’t read local file: \(err)"
                        self.loading = false
                        return
                    }
                }
            }

            // 2. Fallback to Hive Server /api/file-preview (resolves VM files, /api/files/*, and online devices)
            guard let node = IdeStore.shared.node, !node.base.isEmpty else {
                guard !Task.isCancelled, seq == self.loadSeq else { return }
                self.error = "File isn’t on this Mac and Hive Server isn’t connected."
                self.loading = false
                return
            }
            let cleanBase = node.base.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            var comps = URLComponents(string: "\(cleanBase)/api/file-preview")
            comps?.queryItems = [URLQueryItem(name: "path", value: next.path)]
            guard let url = comps?.url else {
                self.error = "Invalid file path."
                self.loading = false
                return
            }
            var req = URLRequest(url: url, timeoutInterval: 15)
            req.setValue("application/json", forHTTPHeaderField: "Accept")
            if !node.token.isEmpty {
                req.setValue("Bearer \(node.token)", forHTTPHeaderField: "Authorization")
            }
            do {
                let (data, resp) = try await URLSession.shared.data(for: req)
                guard !Task.isCancelled, seq == self.loadSeq else { return }
                let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
                let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
                guard status == 200, let obj, obj["ok"] as? Bool == true else {
                    let msg = (obj?["error"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                        ?? (status == 404 ? "File not found on this Mac or Hive server." : "Couldn’t load file (HTTP \(status)).")
                    self.error = msg
                    self.loading = false
                    return
                }
                let rawUrlPath = obj["raw_url"] as? String ?? ""
                let rawURL = rawUrlPath.isEmpty ? nil : IdeStore.serverFileURL(for: rawUrlPath, base: node.base, token: node.token)
                let serverKind = FileViewerKind(rawValue: (obj["kind"] as? String ?? "").lowercased()) ?? next.kind
                if serverKind == .image {
                    FileViewerPanel.shared.close()
                    if let rawURL {
                        ImageLightboxPanel.shared.openSource(rawURL.absoluteString)
                    } else {
                        ImageLightboxPanel.shared.openSource(next.path)
                    }
                    return
                }
                self.displayName = (obj["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? next.name
                self.resolvedPath = (obj["path"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? next.path
                self.fileSize = (obj["size"] as? NSNumber)?.intValue ?? 0
                self.kind = serverKind
                self.content = obj["content"] as? String ?? ""
                self.truncated = obj["truncated"] as? Bool ?? false
                self.remoteRawURL = rawURL
                let src = (obj["source"] as? String ?? "").lowercased()
                self.sourceLabel = switch src {
                case "server": "Hive Server"
                case "files": "Hive Files"
                case "mac": "Mac"
                case "windows": "Windows"
                default: "Hive"
                }
                self.loading = false
            } catch {
                guard !Task.isCancelled, seq == self.loadSeq else { return }
                self.error = "Couldn’t reach Hive Server to preview this file."
                self.loading = false
            }
        }
    }
}

private struct FileViewerCodeView: NSViewRepresentable {
    let text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = false
        scroll.autohidesScrollers = true
        scroll.drawsBackground = true
        scroll.backgroundColor = NSColor(Ink.bg)
        scroll.borderType = .noBorder

        let tv = ReplyTextView(frame: .zero)
        tv.isEditable = false
        tv.isSelectable = true
        tv.isRichText = false
        tv.drawsBackground = true
        tv.backgroundColor = NSColor(Ink.bg)
        tv.textContainerInset = NSSize(width: 24, height: 20)
        tv.textContainer?.widthTracksTextView = true
        tv.isVerticallyResizable = true
        tv.isHorizontallyResizable = false
        tv.autoresizingMask = [.width]
        tv.isCode = true
        tv.wraps = true
        scroll.documentView = tv
        apply(tv)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let tv = scroll.documentView as? ReplyTextView else { return }
        if tv.sourceText != text { apply(tv) }
    }

    private func apply(_ tv: ReplyTextView) {
        tv.sourceText = text
        let ps = NSMutableParagraphStyle()
        ps.lineSpacing = 4
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular),
            .foregroundColor: NSColor(Ink.text),
            .paragraphStyle: ps,
        ]
        tv.textStorage?.setAttributedString(NSAttributedString(string: text, attributes: attrs))
    }
}

private struct FileViewerWebView: NSViewRepresentable {
    let localURL: URL?
    let remoteURL: URL?

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.setValue(false, forKey: "drawsBackground")
        wv.navigationDelegate = context.coordinator
        load(wv, context: context)
        return wv
    }

    func updateNSView(_ wv: WKWebView, context: Context) {
        load(wv, context: context)
    }

    private func load(_ wv: WKWebView, context: Context) {
        let key = localURL?.path ?? remoteURL?.absoluteString ?? ""
        guard !key.isEmpty, context.coordinator.loadedKey != key else { return }
        context.coordinator.loadedKey = key
        if let localURL {
            wv.loadFileURL(localURL, allowingReadAccessTo: localURL.deletingLastPathComponent())
        } else if let remoteURL {
            wv.load(URLRequest(url: remoteURL))
        }
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var loadedKey = ""
        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            if action.navigationType == .linkActivated, let url = action.request.url, ["http", "https"].contains(url.scheme?.lowercased() ?? "") {
                NSWorkspace.shared.open(url)
                decisionHandler(.cancel)
                return
            }
            decisionHandler(.allow)
        }
    }
}

private struct FileViewerContentView: View {
    @ObservedObject var model: FileViewerModel
    let onClose: () -> Void
    let onOpenLink: (String) -> Void

    var body: some View {
        VStack(spacing: 0) {
            headerBar
            Hair()
            bodyArea
        }
        .background(Ink.bg)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            // Space for macOS traffic lights when fullSizeContentView is active
            Spacer().frame(width: 58)
            if !model.history.isEmpty {
                Button { model.goBack() } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Ink.muted)
                        .frame(width: 26, height: 26)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Back")
            }
            Image(systemName: iconName)
                .font(.system(size: 13))
                .foregroundStyle(Ink.honey)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.displayName.isEmpty ? "File" : model.displayName)
                    .font(Ink.subheadFont)
                    .foregroundStyle(Ink.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                let metaParts = [
                    model.fileSize > 0 ? FileViewerTarget.formatBytes(model.fileSize) : "",
                    model.sourceLabel,
                    model.resolvedPath,
                ].filter { !$0.isEmpty }
                if !metaParts.isEmpty {
                    Text(metaParts.joined(separator: ", "))
                        .font(Ink.metaFont)
                        .foregroundStyle(Ink.faint)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(model.resolvedPath)
                }
            }
            Spacer(minLength: 8)
            if model.kind == .markdown && !model.loading && model.error == nil {
                HStack(spacing: 2) {
                    segBtn("Rendered", on: !model.showRawMarkdown) { model.showRawMarkdown = false }
                    segBtn("Raw", on: model.showRawMarkdown) { model.showRawMarkdown = true }
                }.padding(3).background(Ink.bg, in: Capsule())
            }
            if !model.content.isEmpty {
                headerBtn(model.copied ? "Copied" : "Copy") { model.copyContent() }
            }
            if model.localURL != nil {
                headerBtn("Reveal") { model.revealInFinder() }
            }
            if model.localURL != nil || model.remoteRawURL != nil {
                headerBtn(model.openingExternal ? "Opening…" : "Open") { model.openInExternalApp() }
                    .disabled(model.openingExternal)
            }
            Button("Esc", action: onClose)
                .buttonStyle(HandPlain()).handCursor()
                .font(mono(12)).foregroundStyle(Ink.muted)
                .padding(.horizontal, 8).frame(height: 26)
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                .help("Close file viewer (Esc)")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(Ink.card)
    }

    @ViewBuilder private var bodyArea: some View {
        if model.loading {
            VStack(spacing: 10) {
                Spinner()
                Text("Loading \(model.displayName)…")
                    .font(Ink.metaFont)
                    .foregroundStyle(Ink.faint)
            }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let err = model.error {
            VStack(spacing: 12) {
                Image(systemName: "doc.questionmark")
                    .font(.system(size: 24))
                    .foregroundStyle(Ink.faint)
                Text(err)
                    .font(Ink.bodyFont(.medium))
                    .foregroundStyle(Ink.text)
                    .multilineTextAlignment(.center)
                if !model.resolvedPath.isEmpty {
                    Text(model.resolvedPath)
                        .font(mono(12))
                        .foregroundStyle(Ink.faint)
                        .textSelection(.enabled)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 24)
                }
                HStack(spacing: 8) {
                    Button("Retry") { model.reload() }.buttonStyle(Pill(primary: true))
                    if !model.resolvedPath.isEmpty {
                        Button(model.copied ? "Copied path" : "Copy path") { model.copyPath() }.buttonStyle(Pill())
                    }
                }
            }
            .padding(32)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(spacing: 0) {
                if model.truncated {
                    HStack(spacing: 8) {
                        Text("Showing first 1.5 MB of \(FileViewerTarget.formatBytes(model.fileSize)).")
                            .font(Ink.metaFont)
                            .foregroundStyle(Ink.muted)
                        Spacer()
                        if model.localURL != nil || model.remoteRawURL != nil {
                            Button("Open full file") { model.openInExternalApp() }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.link)
                        }
                    }
                    .padding(.horizontal, 20).padding(.vertical, 7)
                    .background(Ink.card)
                    Hair()
                }
                switch model.kind {
                case .markdown where !model.showRawMarkdown:
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            RichOutcomeView(
                                markdown: model.content,
                                baseDir: model.parentDir,
                                onQuote: { snippet in
                                    NSPasteboard.general.clearContents()
                                    NSPasteboard.general.setString(snippet, forType: .string)
                                    IdeStore.shared.flash("Copied quote")
                                },
                                onOpenLink: onOpenLink
                            )
                        }
                        .padding(.horizontal, 32)
                        .padding(.vertical, 24)
                        .frame(maxWidth: 780, alignment: .leading)
                        .frame(maxWidth: .infinity, alignment: .center)
                    }
                    .scrollIndicators(.never)
                case .markdown, .code, .text:
                    FileViewerCodeView(text: model.content)
                case .pdf, .html:
                    FileViewerWebView(localURL: model.localURL, remoteURL: model.remoteRawURL)
                case .binary, .image:
                    VStack(spacing: 12) {
                        Image(systemName: "doc")
                            .font(.system(size: 28))
                            .foregroundStyle(Ink.faint)
                        Text(model.displayName)
                            .font(Ink.subheadFont)
                            .foregroundStyle(Ink.text)
                        Text("Binary file (\(FileViewerTarget.formatBytes(model.fileSize)))")
                            .font(Ink.metaFont)
                            .foregroundStyle(Ink.faint)
                        HStack(spacing: 8) {
                            if model.localURL != nil || model.remoteRawURL != nil {
                                Button("Open in App") { model.openInExternalApp() }.buttonStyle(Pill(primary: true))
                            }
                            if model.localURL != nil {
                                Button("Reveal in Finder") { model.revealInFinder() }.buttonStyle(Pill())
                            }
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
    }

    private var iconName: String {
        switch model.kind {
        case .markdown: "doc.richtext"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .pdf: "doc.text.fill"
        case .html: "globe"
        case .image: "photo"
        case .text, .binary: "doc.text"
        }
    }

    private func segBtn(_ title: String, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(Ink.metaFont(.medium))
                .foregroundStyle(on ? Ink.text : Ink.muted)
                .padding(.horizontal, 10)
                .frame(height: 22)
                .background(on ? Ink.on : Color.clear, in: Capsule())
        }.buttonStyle(HandPlain()).handCursor()
    }

    private func headerBtn(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(Ink.metaFont(.medium))
                .foregroundStyle(Ink.muted)
                .padding(.horizontal, 9)
                .frame(height: 26)
                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
        }.buttonStyle(HandPlain()).handCursor()
    }
}

@MainActor final class FileViewerPanel {
    static let shared = FileViewerPanel()

    private let model = FileViewerModel()
    private var panel: ViewerWindow?

    private final class ViewerWindow: NSPanel {
        var onClose: () -> Void = {}
        override var canBecomeKey: Bool { true }
        override var canBecomeMain: Bool { true }
        override func cancelOperation(_ sender: Any?) { onClose() }
        override func keyDown(with event: NSEvent) {
            if event.keyCode == 53 { onClose(); return }
            super.keyDown(with: event)
        }
    }

    func open(target raw: String, baseDir: String? = nil) {
        guard let parsed = FileViewerTarget.parse(raw, baseDir: baseDir) else {
            IdeStore.shared.openHiveTarget(raw)
            return
        }
        if parsed.kind == .image {
            ImageLightboxPanel.shared.openSource(parsed.isServerApiFile ? parsed.path : parsed.raw)
            return
        }
        let win = ensurePanel()
        win.title = parsed.name
        model.load(target: parsed, pushHistory: win.isVisible)
        if !win.isVisible {
            positionPanel(win)
        }
        win.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    func close() {
        panel?.orderOut(nil)
        model.reset()
    }

    private func ensurePanel() -> ViewerWindow {
        if let existing = panel { return existing }
        let win = ViewerWindow(
            contentRect: NSRect(x: 0, y: 0, width: 880, height: 720),
            styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        win.appearance = NSAppearance(named: .darkAqua)
        win.isOpaque = true
        win.backgroundColor = NSColor(Ink.bg)
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        win.isReleasedWhenClosed = false
        win.minSize = NSSize(width: 560, height: 420)
        win.onClose = { [weak self] in self?.close() }

        let root = FileViewerContentView(
            model: model,
            onClose: { [weak self] in self?.close() },
            onOpenLink: { [weak self] href in
                guard let self else { return }
                let low = href.lowercased()
                if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:") {
                    if let u = URL(string: href) { NSWorkspace.shared.open(u) }
                    return
                }
                if FileViewerTarget.parse(href, baseDir: self.model.parentDir) != nil {
                    self.open(target: href, baseDir: self.model.parentDir)
                } else {
                    IdeStore.shared.openHiveTarget(href)
                }
            }
        )
        win.contentView = NSHostingView(rootView: root)
        self.panel = win
        return win
    }

    private func positionPanel(_ win: ViewerWindow) {
        let host = NSApp.keyWindow ?? NSApp.mainWindow
        if let hostFrame = host?.frame, hostFrame.width > 200 {
            let x = hostFrame.midX - win.frame.width / 2
            let y = hostFrame.midY - win.frame.height / 2
            win.setFrameOrigin(NSPoint(x: x, y: y))
        } else {
            win.center()
        }
    }
}
