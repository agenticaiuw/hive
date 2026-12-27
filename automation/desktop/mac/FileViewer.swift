import AppKit
import Foundation
import SwiftUI
import WebKit

enum FileViewerKind: String, Equatable {
    case markdown, code, text, pdf, html, image, binary
}

enum FileMentionLinker {
    static let recognizedExtensions: Set<String> = [
        "md", "markdown", "mdx", "txt", "pdf", "html", "htm", "sh", "bash", "zsh",
        "rs", "swift", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "svelte",
        "json", "toml", "yaml", "yml", "css", "scss", "sql", "lean", "c", "h",
        "cpp", "go", "java", "kt", "csv", "tsv", "xml", "png", "jpg", "jpeg",
        "webp", "svg", "tex",
    ]
    private static let blockedDomains: Set<String> = [
        "com", "org", "net", "io", "ai", "dev", "app", "edu", "gov", "co", "uk", "me", "gg", "xyz",
    ]
    private static let proseRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"(?<![A-Za-z0-9_@:/])((?:\./|\.\./|~/|/)?(?:(?:[A-Za-z0-9_.\-]+(?: \d+[A-Za-z0-9_\-]*)?)/)*[A-Za-z0-9_][A-Za-z0-9_.\-]*\.([A-Za-z]{1,10}))(?::(\d+)(?::\d+)?)?(?![A-Za-z0-9_/]|\.[A-Za-z0-9])"#
    )
    private static let codeRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^((?:\./|\.\./|~/|/)?(?:[A-Za-z0-9_.\- ]+/)*[A-Za-z0-9_][A-Za-z0-9_.\-]*\.([A-Za-z]{1,10}))(?::(\d+)(?::\d+)?)?(?:#L\d+(?:-L?\d+)?)?$"#
    )
    static let dismissOverlayNotification = Notification.Name("HiveDismissTaskOverlay")
    private static let hiveRouteCodeRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^(?:(?:hive://app/|/app/)([A-Za-z0-9][A-Za-z0-9._-]{0,95})|/api/tasks/(\d+)/view)$"#,
        options: [.caseInsensitive]
    )
    private static let hiveRouteProseRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"(?<![A-Za-z0-9_@:/-])(?:(?:hive://app/|/app/)([A-Za-z0-9][A-Za-z0-9._-]{0,95})|/api/tasks/(\d+)/view)(?![A-Za-z0-9_/-])"#,
        options: [.caseInsensitive]
    )

    static func matchHiveRouteCodeSpan(_ rawCode: String) -> URL? {
        let trimmed = rawCode.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 140, !trimmed.contains("\n"), let re = hiveRouteCodeRegex else { return nil }
        let ns = trimmed as NSString
        guard let m = re.firstMatch(in: trimmed, range: NSRange(location: 0, length: ns.length)) else { return nil }
        if m.range(at: 1).location != NSNotFound {
            let slug = ns.substring(with: m.range(at: 1)).trimmingCharacters(in: CharacterSet(charactersIn: "."))
            return slug.isEmpty ? nil : URL(string: "hive://app/\(slug)")
        }
        if m.range(at: 2).location != NSNotFound {
            return URL(string: "hive://task-view/\(ns.substring(with: m.range(at: 2)))")
        }
        return nil
    }

    static func extractHiveAppSlugs(from text: String) -> [String] {
        guard !text.isEmpty, let re = hiveRouteProseRegex else { return [] }
        let ns = text as NSString
        var seen: Set<String> = []
        var out: [String] = []
        for m in re.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
            if m.range(at: 1).location != NSNotFound {
                let slug = ns.substring(with: m.range(at: 1)).trimmingCharacters(in: CharacterSet(charactersIn: "."))
                if !slug.isEmpty, seen.insert(slug.lowercased()).inserted { out.append(slug) }
            }
        }
        return out
    }

    static func isValidExtension(_ ext: String) -> Bool {
        let low = ext.lowercased()
        return recognizedExtensions.contains(low) && !blockedDomains.contains(low)
    }

    static func matchCodeSpan(_ rawCode: String) -> (path: String, line: String?)? {
        let trimmed = rawCode.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 260, !trimmed.contains("\n") else { return nil }
        let low = trimmed.lowercased()
        if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:") || trimmed.contains("://") || trimmed.contains("@") {
            return nil
        }
        if trimmed.contains("&&") || trimmed.contains("||") || trimmed.contains("|") || trimmed.contains(";") || trimmed.contains("=") || trimmed.contains("$") {
            return nil
        }
        guard let re = codeRegex else { return nil }
        let ns = trimmed as NSString
        guard let m = re.firstMatch(in: trimmed, range: NSRange(location: 0, length: ns.length)),
              m.range(at: 1).location != NSNotFound,
              m.range(at: 2).location != NSNotFound else { return nil }
        let path = ns.substring(with: m.range(at: 1))
        let ext = ns.substring(with: m.range(at: 2))
        guard isValidExtension(ext) else { return nil }
        // Reject version-like tokens such as v1.2.3
        if path.range(of: #"^v?\d+(?:\.\d+)+$"#, options: [.regularExpression, .caseInsensitive]) != nil { return nil }
        let line = m.range(at: 3).location != NSNotFound ? ns.substring(with: m.range(at: 3)) : nil
        return (path, line)
    }

    static func fileURL(for rawPath: String, line: String? = nil, projectSlug: String? = nil, baseDir: String? = nil) -> URL? {
        var clean = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return nil }
        var anchor = line.map { "L\($0)" } ?? ""
        if let hashIdx = clean.firstIndex(of: "#") {
            if anchor.isEmpty { anchor = String(clean[clean.index(after: hashIdx)...]) }
            clean = String(clean[..<hashIdx])
        }
        if clean.hasPrefix("./") && clean.count > 2 {
            clean = String(clean.dropFirst(2))
        }
        if let baseDir, !baseDir.isEmpty, !clean.hasPrefix("/"), !clean.hasPrefix("~") {
            let localPath = URL(fileURLWithPath: baseDir).appendingPathComponent(clean).standardized.path
            if FileManager.default.fileExists(atPath: localPath) {
                var comps = URLComponents(url: URL(fileURLWithPath: localPath), resolvingAgainstBaseURL: false)
                if !anchor.isEmpty { comps?.fragment = anchor }
                return comps?.url ?? URL(fileURLWithPath: localPath)
            }
        }
        var comps = URLComponents()
        comps.scheme = "hive"
        comps.host = "file"
        var items = [URLQueryItem(name: "path", value: clean)]
        if let slug = projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines), !slug.isEmpty {
            items.append(URLQueryItem(name: "project", value: slug))
        }
        if let dir = baseDir?.trimmingCharacters(in: .whitespacesAndNewlines), !dir.isEmpty {
            items.append(URLQueryItem(name: "base_dir", value: dir))
        }
        comps.queryItems = items
        if !anchor.isEmpty { comps.fragment = anchor }
        return comps.url
    }

    static func linkifyProse(
        _ text: String,
        baseAttrs: [NSAttributedString.Key: Any],
        linkColor: NSColor,
        projectSlug: String? = nil,
        baseDir: String? = nil
    ) -> NSAttributedString {
        guard text.contains("."), let re = proseRegex else {
            return NSAttributedString(string: text, attributes: baseAttrs)
        }
        let ns = text as NSString
        let matches = re.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return NSAttributedString(string: text, attributes: baseAttrs) }
        let out = NSMutableAttributedString()
        var cursor = 0
        for m in matches {
            guard m.range.location >= cursor,
                  m.range(at: 1).location != NSNotFound,
                  m.range(at: 2).location != NSNotFound else { continue }
            let path = ns.substring(with: m.range(at: 1))
            let ext = ns.substring(with: m.range(at: 2))
            guard isValidExtension(ext) else { continue }
            // Inspect enclosing whitespace-delimited token to skip URLs, emails, and domain hosts
            var tokStart = m.range.location
            while tokStart > 0 {
                let ch = ns.character(at: tokStart - 1)
                if ch == 32 || ch == 9 || ch == 10 || ch == 13 || ch == 40 || ch == 91 || ch == 60 || ch == 34 || ch == 39 { break }
                tokStart -= 1
            }
            let prefixInToken = ns.substring(with: NSRange(location: tokStart, length: m.range.location - tokStart)).lowercased()
            if prefixInToken.contains("://") || prefixInToken.contains("www.") || prefixInToken.contains("@") || prefixInToken.hasPrefix("mailto:") {
                continue
            }
            if path.range(of: #"^v?\d+(?:\.\d+)+$"#, options: [.regularExpression, .caseInsensitive]) != nil { continue }
            let line = m.range(at: 3).location != NSNotFound ? ns.substring(with: m.range(at: 3)) : nil
            guard let url = fileURL(for: path, line: line, projectSlug: projectSlug, baseDir: baseDir) else { continue }
            if m.range.location > cursor {
                out.append(NSAttributedString(string: ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor)), attributes: baseAttrs))
            }
            var linkAttrs = baseAttrs
            linkAttrs[.foregroundColor] = linkColor
            linkAttrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
            linkAttrs[.link] = url
            out.append(NSAttributedString(string: ns.substring(with: m.range), attributes: linkAttrs))
            cursor = m.range.location + m.range.length
        }
        let baseOut: NSMutableAttributedString
        if cursor == 0 {
            baseOut = NSMutableAttributedString(string: text, attributes: baseAttrs)
        } else {
            if cursor < ns.length {
                out.append(NSAttributedString(string: ns.substring(from: cursor), attributes: baseAttrs))
            }
            baseOut = out
        }
        guard let rre = hiveRouteProseRegex else { return baseOut }
        let bns = baseOut.string as NSString
        for m in rre.matches(in: baseOut.string, range: NSRange(location: 0, length: bns.length)) {
            if baseOut.attribute(.link, at: m.range.location, effectiveRange: nil) != nil { continue }
            var routeURL: URL? = nil
            if m.range(at: 1).location != NSNotFound {
                let slug = bns.substring(with: m.range(at: 1)).trimmingCharacters(in: CharacterSet(charactersIn: "."))
                if !slug.isEmpty { routeURL = URL(string: "hive://app/\(slug)") }
            } else if m.range(at: 2).location != NSNotFound {
                routeURL = URL(string: "hive://task-view/\(bns.substring(with: m.range(at: 2)))")
            }
            if let routeURL {
                baseOut.addAttribute(.foregroundColor, value: linkColor, range: m.range)
                baseOut.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: m.range)
                baseOut.addAttribute(.link, value: routeURL, range: m.range)
            }
        }
        return baseOut
    }

    static func extractMentionedPaths(from texts: [String]) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        let inlineCodeRe = try? NSRegularExpression(pattern: #"`([^`\n]+)`"#)
        let mdLinkRe = try? NSRegularExpression(pattern: #"\[[^\]]+\]\((?:<([^>\n]+)>|([^)\s]+))\)"#)
        func add(_ raw: String) {
            var p = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if p.hasPrefix("./") && p.count > 2 { p = String(p.dropFirst(2)) }
            if let h = p.firstIndex(of: "#") { p = String(p[..<h]) }
            guard !p.isEmpty, seen.insert(p.lowercased()).inserted else { return }
            out.append(p)
        }
        for txt in texts where !txt.isEmpty {
            let ns = txt as NSString
            if let mdLinkRe {
                for m in mdLinkRe.matches(in: txt, range: NSRange(location: 0, length: ns.length)) {
                    let hr = m.range(at: 1).location != NSNotFound ? m.range(at: 1) : m.range(at: 2)
                    guard hr.location != NSNotFound else { continue }
                    let href = ns.substring(with: hr)
                    if let t = FileViewerTarget.parse(href), !t.isServerApiFile, isValidExtension(t.ext) { add(t.path) }
                }
            }
            if let inlineCodeRe {
                for m in inlineCodeRe.matches(in: txt, range: NSRange(location: 0, length: ns.length)) {
                    if let hit = matchCodeSpan(ns.substring(with: m.range(at: 1))) { add(hit.path) }
                }
            }
            if let re = proseRegex {
                for m in re.matches(in: txt, range: NSRange(location: 0, length: ns.length)) {
                    guard m.range(at: 1).location != NSNotFound, m.range(at: 2).location != NSNotFound else { continue }
                    let path = ns.substring(with: m.range(at: 1))
                    let ext = ns.substring(with: m.range(at: 2))
                    guard isValidExtension(ext) else { continue }
                    var tokStart = m.range.location
                    while tokStart > 0 {
                        let ch = ns.character(at: tokStart - 1)
                        if ch == 32 || ch == 9 || ch == 10 || ch == 13 || ch == 40 || ch == 91 || ch == 60 || ch == 34 || ch == 39 { break }
                        tokStart -= 1
                    }
                    let pre = ns.substring(with: NSRange(location: tokStart, length: m.range.location - tokStart)).lowercased()
                    if pre.contains("://") || pre.contains("www.") || pre.contains("@") { continue }
                    add(path)
                }
            }
        }
        return out.sorted { a, b in
            let am = ["md", "markdown", "mdx"].contains((a as NSString).pathExtension.lowercased()) ? 0 : 1
            let bm = ["md", "markdown", "mdx"].contains((b as NSString).pathExtension.lowercased()) ? 0 : 1
            if am != bm { return am < bm }
            return a.lowercased() < b.lowercased()
        }
    }
}

struct FileViewerTarget: Equatable {
    let raw: String
    let path: String
    let name: String
    let ext: String
    let anchor: String
    let isServerApiFile: Bool
    let kind: FileViewerKind
    let projectSlug: String?
    let baseDir: String?

    init(raw: String, path: String, name: String, ext: String, anchor: String, isServerApiFile: Bool, kind: FileViewerKind, projectSlug: String? = nil, baseDir: String? = nil) {
        self.raw = raw; self.path = path; self.name = name; self.ext = ext
        self.anchor = anchor; self.isServerApiFile = isServerApiFile; self.kind = kind
        self.projectSlug = projectSlug; self.baseDir = baseDir
    }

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

    static func parse(_ rawInput: String, baseDir: String? = nil, projectSlug: String? = nil) -> FileViewerTarget? {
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
        var parsedSlug = projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)
        var parsedBaseDir = baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)

        if low.hasPrefix("/api/files/") || low.hasPrefix("api/files/") {
            isApiFile = true
            let qFree = body.split(separator: "?", maxSplits: 1).first.map(String.init) ?? body
            cleanPath = qFree.hasPrefix("/") ? qFree : "/\(qFree)"
        } else if low.hasPrefix("hive://file?") {
            let comps = URLComponents(string: t)
            let extracted = comps?.queryItems?.first(where: { $0.name == "path" })?.value
                ?? body.split(separator: "?", maxSplits: 1).dropFirst().first
                    .flatMap { String($0).split(separator: "&").first(where: { $0.hasPrefix("path=") }) }
                    .map { let v = String($0.dropFirst(5)); return v.removingPercentEncoding ?? v }
            if let qProj = comps?.queryItems?.first(where: { $0.name == "project" })?.value?.trimmingCharacters(in: .whitespacesAndNewlines), !qProj.isEmpty {
                parsedSlug = qProj
            }
            if let qDir = comps?.queryItems?.first(where: { $0.name == "base_dir" })?.value?.trimmingCharacters(in: .whitespacesAndNewlines), !qDir.isEmpty {
                parsedBaseDir = qDir
            }
            guard let p = extracted?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty else { return nil }
            cleanPath = p.hasPrefix("~") ? (p as NSString).expandingTildeInPath : p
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
        } else if let slug = parsedSlug, !slug.isEmpty, !body.isEmpty, !body.contains("://"), !body.hasPrefix("/") {
            cleanPath = body.removingPercentEncoding ?? body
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
            kind: kind,
            projectSlug: (parsedSlug?.isEmpty == false) ? parsedSlug : nil,
            baseDir: (parsedBaseDir?.isEmpty == false) ? parsedBaseDir : nil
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

    func load(target next: FileViewerTarget, pushHistory: Bool = true, projectSlug: String? = nil, baseDir: String? = nil) {
        if pushHistory, let cur = target, cur != next {
            history.append(cur)
            if history.count > 24 { history.removeFirst() }
        }
        loadTask?.cancel()
        loadSeq += 1
        let seq = loadSeq

        let effSlug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? next.projectSlug
        let effBaseDir = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? next.baseDir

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
                let candidatePaths: [String] = {
                    if next.path.hasPrefix("/") { return [next.path] }
                    if let d = effBaseDir, !d.isEmpty {
                        return [URL(fileURLWithPath: d).appendingPathComponent(next.path).standardized.path]
                    }
                    return []
                }()
                if let locPath = candidatePaths.first(where: { p in
                    var isDir: ObjCBool = false
                    return FileManager.default.fileExists(atPath: p, isDirectory: &isDir) && !isDir.boolValue
                }) {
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
                            ImageLightboxPanel.shared.openSource(URL(fileURLWithPath: locPath).absoluteString)
                            self.loading = false
                            return
                        }
                        self.localURL = URL(fileURLWithPath: locPath)
                        self.resolvedPath = locPath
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

            // 2. Fallback to Hive Server /api/file-preview (resolves VM files, project-scoped paths, /api/files/*, and online devices)
            guard let node = IdeStore.shared.node, !node.base.isEmpty else {
                guard !Task.isCancelled, seq == self.loadSeq else { return }
                self.error = "File isn’t on this Mac and Hive Server isn’t connected."
                self.loading = false
                return
            }
            let cleanBase = node.base.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            var comps = URLComponents(string: "\(cleanBase)/api/file-preview")
            var qItems = [URLQueryItem(name: "path", value: next.path)]
            if let effSlug, !effSlug.isEmpty { qItems.append(URLQueryItem(name: "project", value: effSlug)) }
            if let effBaseDir, !effBaseDir.isEmpty { qItems.append(URLQueryItem(name: "base_dir", value: effBaseDir)) }
            comps?.queryItems = qItems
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
                    if let rawURL {
                        ImageLightboxPanel.shared.openSource(rawURL.absoluteString)
                    } else {
                        ImageLightboxPanel.shared.openSource(next.path)
                    }
                    self.loading = false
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

struct FileViewerContentView: View {
    @ObservedObject var model: FileViewerModel
    var embedded: Bool = false
    var projectSlug: String? = nil
    let onClose: () -> Void
    let onOpenLink: (String) -> Void
    var onShowFilesList: (() -> Void)? = nil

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
        HStack(spacing: embedded ? 6 : 10) {
            if !embedded {
                // Space for macOS traffic lights when fullSizeContentView is active
                Spacer().frame(width: 58)
            }
            if let onShowFilesList, embedded {
                Button(action: onShowFilesList) {
                    HStack(spacing: 4) {
                        Image(systemName: "folder").font(.system(size: 11))
                        Text("Files").font(Ink.metaFont(.medium))
                    }
                    .foregroundStyle(Ink.muted)
                    .padding(.horizontal, 7).frame(height: 24)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Browse project files")
            }
            if !model.history.isEmpty {
                Button { model.goBack() } label: {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Ink.muted)
                        .frame(width: 24, height: 24)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Back")
            }
            Image(systemName: iconName)
                .font(.system(size: 12))
                .foregroundStyle(Ink.honey)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.displayName.isEmpty ? "File" : model.displayName)
                    .font(embedded ? Ink.bodyFont(.medium) : Ink.subheadFont)
                    .foregroundStyle(Ink.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                let metaParts = [
                    model.fileSize > 0 ? FileViewerTarget.formatBytes(model.fileSize) : "",
                    model.sourceLabel,
                    embedded ? "" : model.resolvedPath,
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
            Spacer(minLength: 4)
            if model.kind == .markdown && !model.loading && model.error == nil {
                HStack(spacing: 2) {
                    segBtn("Rendered", on: !model.showRawMarkdown) { model.showRawMarkdown = false }
                    segBtn("Raw", on: model.showRawMarkdown) { model.showRawMarkdown = true }
                }.padding(2).background(Ink.bg, in: Capsule())
            }
            if !model.content.isEmpty {
                headerBtn(model.copied ? "Copied" : "Copy") { model.copyContent() }
            }
            if !embedded && model.localURL != nil {
                headerBtn("Reveal") { model.revealInFinder() }
            }
            if model.localURL != nil || model.remoteRawURL != nil {
                headerBtn(model.openingExternal ? "Opening…" : "Open") { model.openInExternalApp() }
                    .disabled(model.openingExternal)
            }
            if !embedded {
                Button("Esc", action: onClose)
                    .buttonStyle(HandPlain()).handCursor()
                    .font(mono(12)).foregroundStyle(Ink.muted)
                    .padding(.horizontal, 8).frame(height: 26)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                    .help("Close file viewer (Esc)")
            }
        }
        .padding(.horizontal, embedded ? 12 : 16)
        .padding(.vertical, embedded ? 8 : 10)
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
                                projectSlug: projectSlug ?? model.target?.projectSlug,
                                onQuote: { snippet in
                                    NSPasteboard.general.clearContents()
                                    NSPasteboard.general.setString(snippet, forType: .string)
                                    IdeStore.shared.flash("Copied quote")
                                },
                                onOpenLink: onOpenLink
                            )
                        }
                        .padding(.horizontal, embedded ? 16 : 32)
                        .padding(.vertical, embedded ? 14 : 24)
                        .frame(maxWidth: embedded ? .infinity : 780, alignment: .leading)
                        .frame(maxWidth: .infinity, alignment: embedded ? .leading : .center)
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
    var openInRightPanelHandler: ((String, String?, String?) -> Bool)?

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

    func open(target raw: String, baseDir: String? = nil, projectSlug: String? = nil) {
        guard let parsed = FileViewerTarget.parse(raw, baseDir: baseDir, projectSlug: projectSlug) else {
            IdeStore.shared.openHiveTarget(raw, projectSlug: projectSlug, baseDir: baseDir)
            return
        }
        if parsed.kind == .image {
            ImageLightboxPanel.shared.openSource(parsed.isServerApiFile ? parsed.path : parsed.raw)
            return
        }
        if let handler = openInRightPanelHandler, handler(raw, projectSlug ?? parsed.projectSlug, baseDir ?? parsed.baseDir) {
            NotificationCenter.default.post(name: FileMentionLinker.dismissOverlayNotification, object: nil)
            return
        }
        let win = ensurePanel()
        win.title = parsed.name
        model.load(target: parsed, pushHistory: win.isVisible, projectSlug: projectSlug, baseDir: baseDir)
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


struct InteractiveDeliverable: Identifiable, Equatable {
    enum Kind: Equatable { case taskView, app, htmlFile }
    let id: String
    let kind: Kind
    let label: String
    let target: String
    let externalPath: String?
}

extension FileMentionLinker {
    static func extractInteractiveDeliverables(task: TaskItem, outcomeText: String) -> [InteractiveDeliverable] {
        var out: [InteractiveDeliverable] = []
        var seen: Set<String> = []
        let appSlugs = extractHiveAppSlugs(from: outcomeText)
        for slug in appSlugs {
            let path = "/app/\(slug)"
            if seen.insert(path.lowercased()).inserted {
                out.append(InteractiveDeliverable(id: "app:\(slug)", kind: .app, label: "Open /app/\(slug)", target: "hive://app/\(slug)", externalPath: path))
            }
        }
        if task.hasView {
            let path = "/api/tasks/\(task.id)/view"
            if seen.insert(path.lowercased()).inserted {
                out.append(InteractiveDeliverable(id: "view:\(task.id)", kind: .taskView, label: appSlugs.isEmpty ? "Open interactive dashboard" : "Open Workspace view", target: "hive://task-view/\(task.id)", externalPath: path))
            }
        }
        for p in extractMentionedPaths(from: [outcomeText]) {
            let ext = (p as NSString).pathExtension.lowercased()
            if (ext == "html" || ext == "htm"), seen.insert("file:" + p.lowercased()).inserted {
                let name = (p as NSString).lastPathComponent
                out.append(InteractiveDeliverable(id: "html:\(p)", kind: .htmlFile, label: "View \(name.isEmpty ? p : name)", target: p, externalPath: nil))
            }
        }
        return Array(out.prefix(4))
    }
}

struct InteractiveDeliverablesBar: View {
    let task: TaskItem
    let outcomeText: String
    var projectSlug: String? = nil
    var baseDir: String? = nil
    @ObservedObject var s: IdeStore

    var body: some View {
        let items = FileMentionLinker.extractInteractiveDeliverables(task: task, outcomeText: outcomeText)
        if !items.isEmpty {
            ScrollView(.horizontal) {
                HStack(spacing: 8) {
                    ForEach(items) { item in
                        HStack(spacing: 0) {
                            Button {
                                if item.kind == .htmlFile {
                                    FileViewerPanel.shared.open(target: item.target, baseDir: baseDir, projectSlug: projectSlug)
                                } else {
                                    s.openHiveTarget(item.target, projectSlug: projectSlug, baseDir: baseDir)
                                }
                            } label: {
                                HStack(spacing: 6) {
                                    Image(systemName: item.kind == .htmlFile ? "doc.richtext" : "globe")
                                        .font(.system(size: 11.5, weight: .semibold))
                                        .foregroundStyle(Ink.honey)
                                    Text(item.label)
                                        .font(Ink.metaFont(.medium))
                                        .foregroundStyle(Ink.text)
                                        .lineLimit(1)
                                }
                                .padding(.horizontal, 10)
                                .frame(height: 28)
                                .contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor()
                            if let ext = item.externalPath, let n = s.node,
                               let u = IdeStore.serverFileURL(for: ext, base: n.base, token: n.token) {
                                Rectangle().fill(Ink.line).frame(width: 1, height: 14)
                                Button {
                                    NSWorkspace.shared.open(u)
                                } label: {
                                    Image(systemName: "arrow.up.right.square")
                                        .font(.system(size: 11, weight: .medium))
                                        .foregroundStyle(Ink.muted)
                                        .frame(width: 26, height: 28)
                                        .contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor().help("Open in default browser")
                            }
                        }
                        .background(Ink.honeyBg.opacity(0.65), in: RoundedRectangle(cornerRadius: 8))
                        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.honey.opacity(0.45)))
                    }
                }
            }.scrollIndicators(.never)
        }
    }
}
