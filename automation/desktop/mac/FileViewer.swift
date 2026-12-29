import AppKit
import AVFoundation
import AVKit
import Foundation
import SwiftUI
import WebKit

enum FileViewerKind: String, Equatable {
    case markdown, code, text, pdf, html, image, video, audio, binary
}

enum FileMentionLinker {
    static let recognizedExtensions: Set<String> = [
        "md", "markdown", "mdx", "txt", "pdf", "html", "htm", "sh", "bash", "zsh",
        "rs", "swift", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "svelte",
        "json", "toml", "yaml", "yml", "css", "scss", "sql", "lean", "c", "h",
        "cpp", "go", "java", "kt", "csv", "tsv", "xml", "png", "jpg", "jpeg",
        "webp", "gif", "heic", "svg", "tex", "mp4", "m4v", "mov", "webm", "ogv", "mp3", "m4a",
        "wav", "ogg", "flac", "aac",
    ]
    private static let blockedDomains: Set<String> = [
        "com", "org", "net", "io", "ai", "dev", "app", "edu", "gov", "co", "uk", "me", "gg", "xyz",
    ]
    private static let proseRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"(?<![A-Za-z0-9_@:/])((?:\./|\.\./|~/|/)?(?:(?:[A-Za-z0-9_.\-]+(?: \d+[A-Za-z0-9_\-]*)?)/)*[A-Za-z0-9_][A-Za-z0-9_.\-]*\.([A-Za-z]{1,10}))(?::(\d+)(?::\d+)?|#(L\d+(?:-L?\d+)?))?(?![A-Za-z0-9_/]|\.[A-Za-z0-9])"#
    )
    private static let codeRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^((?:\./|\.\./|~/|/)?(?:[A-Za-z0-9_.\- ]+/)*[A-Za-z0-9_][A-Za-z0-9_.\-]*\.([A-Za-z]{1,10}))(?::(\d+)(?::\d+)?)?(?:#(L\d+(?:-L?\d+)?))?$"#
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
        let line: String? = m.range(at: 3).location != NSNotFound ? ns.substring(with: m.range(at: 3))
            : (m.range(at: 4).location != NSNotFound ? ns.substring(with: m.range(at: 4)) : nil)
        return (path, line)
    }

    static func fileURL(for rawPath: String, line: String? = nil, projectSlug: String? = nil, baseDir: String? = nil) -> URL? {
        var clean = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return nil }
        var anchor = line.map { ($0.hasPrefix("L") || $0.hasPrefix("l")) ? $0 : "L\($0)" } ?? ""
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
            let line: String? = m.range(at: 3).location != NSNotFound ? ns.substring(with: m.range(at: 3))
                : (m.range(at: 4).location != NSNotFound ? ns.substring(with: m.range(at: 4)) : nil)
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

    static func extractMentionedPaths(from texts: [String], preserveOrder: Bool = false) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        let inlineCodeRe = try? NSRegularExpression(pattern: #"`([^`\n]+)`"#)
        let mdLinkRe = try? NSRegularExpression(pattern: #"\[[^\]]+\]\((?:<([^>\n]+)>|([^)\s]+))\)"#)
        let apiFileRe = try? NSRegularExpression(pattern: #"(?<![A-Za-z0-9_])(/api/files/[^\s<>"'\)\]`]+)"#, options: [.caseInsensitive])
        func add(_ raw: String) {
            var p = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if p.hasPrefix("./") && p.count > 2 { p = String(p.dropFirst(2)) }
            if let h = p.firstIndex(of: "#") { p = String(p[..<h]) }
            if let q = p.firstIndex(of: "?"), p.lowercased().hasPrefix("/api/files/") { p = String(p[..<q]) }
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
                    if let t = FileViewerTarget.parse(href), (t.isServerApiFile || isValidExtension(t.ext)) { add(t.path) }
                }
            }
            if let apiFileRe {
                for m in apiFileRe.matches(in: txt, range: NSRange(location: 0, length: ns.length)) {
                    if m.range(at: 1).location != NSNotFound { add(ns.substring(with: m.range(at: 1))) }
                }
            }
            if let inlineCodeRe {
                for m in inlineCodeRe.matches(in: txt, range: NSRange(location: 0, length: ns.length)) {
                    let span = ns.substring(with: m.range(at: 1))
                    if span.lowercased().hasPrefix("/api/files/") { add(span) }
                    else if let hit = matchCodeSpan(span) { add(hit.path) }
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
        if preserveOrder { return out }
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
        case "mp4", "m4v", "mov", "webm", "ogv": return .video
        case "mp3", "m4a", "wav", "ogg", "flac", "aac": return .audio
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

        // Split fragment anchor (#L10-L20, #section) or trailing :line(:col)
        var body = t, anchor = ""
        if let hashIdx = t.firstIndex(of: "#") {
            body = String(t[..<hashIdx]); anchor = String(t[t.index(after: hashIdx)...])
        } else if !low.hasPrefix("hive://file?"), let m = body.range(of: #":(\d+)(?:-(\d+))?(?::\d+)?$"#, options: .regularExpression) {
            let prefix = String(body[..<m.lowerBound])
            if FileMentionLinker.isValidExtension(((prefix as NSString).lastPathComponent as NSString).pathExtension.lowercased()) {
                let tail = String(body[m].dropFirst()).split(separator: ":", maxSplits: 1).first.map(String.init) ?? ""
                body = prefix; anchor = tail.contains("-") ? "L\(tail.replacingOccurrences(of: "-", with: "-L"))" : "L\(tail)"
            }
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
        let name = (cleanPath as NSString).lastPathComponent, rawExt = (name as NSString).pathExtension.lowercased()
        let lowName = name.lowercased(), ext = rawExt.isEmpty ? (lowName == "dockerfile" ? "dockerfile" : (lowName == "makefile" ? "makefile" : "")) : rawExt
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
    @Published var showRawMarkdown = false; @Published var copied = false; @Published var openingExternal = false; @Published var jumpSeq = 0
    @Published var diffText = ""; @Published var showDiff = false; @Published var loadingDiff = false; @Published var diffFetchedKey = ""
    private var loadSeq = 0, diffSeq = 0; private var loadTask: Task<Void, Never>?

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

    private static func preferredEditorURL() -> URL? {
        for (bid, path) in [("com.todesktop.230313mzl4w4u92", "/Applications/Cursor.app"), ("com.microsoft.VSCode", "/Applications/Visual Studio Code.app"), ("com.apple.dt.Xcode", "/Applications/Xcode.app")] {
            if let u = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bid) { return u }
            if FileManager.default.fileExists(atPath: path) { return URL(fileURLWithPath: path) }
        }
        return nil
    }
    private func launchLocal(_ url: URL, preferEditor: Bool) {
        if preferEditor, let ed = Self.preferredEditorURL() {
            NSWorkspace.shared.open([url], withApplicationAt: ed, configuration: NSWorkspace.OpenConfiguration()) { _, err in if err != nil { NSWorkspace.shared.open(url) } }
            return
        }
        NSWorkspace.shared.open(url)
    }
    func downloadFile() {
        let panel = NSSavePanel(); panel.nameFieldStringValue = displayName.isEmpty ? "file" : displayName
        guard panel.runModal() == .OK, let dest = panel.url else { return }
        if let localURL, FileManager.default.fileExists(atPath: localURL.path) { try? FileManager.default.removeItem(at: dest); try? FileManager.default.copyItem(at: localURL, to: dest); return }
        if !content.isEmpty, let d = content.data(using: .utf8) { try? d.write(to: dest, options: .atomic); return }
        guard let rawURL = remoteRawURL else { return }
        let fname = displayName.isEmpty ? "file" : displayName, isMedia = kind == .video || kind == .audio
        Task {
            if isMedia, let cached = try? await FileViewerMediaView.downloadToCache(remoteURL: rawURL, fileName: fname, forceRefresh: false, onProgress: { _ in }) { try? FileManager.default.removeItem(at: dest); try? FileManager.default.copyItem(at: cached, to: dest); return }
            if let (data, resp) = try? await URLSession.shared.data(from: rawURL), (resp as? HTTPURLResponse)?.statusCode == 200 { try? data.write(to: dest, options: .atomic) }
        }
    }

    func openInEditor() { openFile(preferEditor: true) }
    func openInExternalApp() { openFile(preferEditor: false) }
    private func openFile(preferEditor: Bool) {
        if let localURL, FileManager.default.fileExists(atPath: localURL.path) { launchLocal(localURL, preferEditor: preferEditor); return }
        guard let rawURL = remoteRawURL, !openingExternal else { return }
        openingExternal = true
        let safeName = displayName.isEmpty ? "hive-file" : displayName.replacingOccurrences(of: "/", with: "_"), isMedia = kind == .video || kind == .audio
        Task {
            defer { Task { @MainActor in self.openingExternal = false } }
            do {
                if isMedia { let cached = try await FileViewerMediaView.downloadToCache(remoteURL: rawURL, fileName: safeName, forceRefresh: false, onProgress: { _ in }); await MainActor.run { self.launchLocal(cached, preferEditor: preferEditor) }; return }
                let (data, resp) = try await URLSession.shared.data(from: rawURL); guard (resp as? HTTPURLResponse)?.statusCode == 200 else { return }
                let dir = FileManager.default.temporaryDirectory.appendingPathComponent("hive-preview", isDirectory: true); try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                let dest = dir.appendingPathComponent(safeName); try data.write(to: dest, options: .atomic); await MainActor.run { self.launchLocal(dest, preferEditor: preferEditor) }
            } catch {}
        }
    }

    func resolvedLocalFilePath(baseDir: String? = nil, projectSlug: String? = nil) -> String? {
        let isFile: (String) -> Bool = { p in
            guard !p.isEmpty else { return false }
            var isDir: ObjCBool = false
            return FileManager.default.fileExists(atPath: p, isDirectory: &isDir) && !isDir.boolValue
        }
        if let lp = localURL?.path, isFile(lp) { return lp }
        let rawPaths = [resolvedPath, target?.path ?? ""].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        for p in rawPaths {
            let exp = p.hasPrefix("~") ? (p as NSString).expandingTildeInPath : p
            if exp.hasPrefix("/"), isFile(exp) { return exp }
        }
        let slug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? target?.projectSlug ?? ""
        let dirs = [baseDir, target?.baseDir, slug.isEmpty ? nil : IdeStore.shared.resolvedProjectBaseDir(slug: slug)]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        for p in rawPaths where !p.hasPrefix("/") {
            let clean = p.hasPrefix("./") ? String(p.dropFirst(2)) : p
            for dir in dirs {
                let joined = URL(fileURLWithPath: dir).appendingPathComponent(clean).standardized.path
                if isFile(joined) { return joined }
            }
        }
        return nil
    }

    nonisolated static func computeLocalGitDiff(localPath: String, allowCommitFallback: Bool = true) -> String {
        let trimmed = localPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let dir = (trimmed as NSString).deletingLastPathComponent, nm = (trimmed as NSString).lastPathComponent
        guard !dir.isEmpty, !nm.isEmpty, FileManager.default.fileExists(atPath: dir) else { return "" }
        let (okHead, headOut) = IdeStore.runSync("/usr/bin/git", ["diff", "HEAD", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
        if okHead && !headOut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return headOut }
        let (okWt, wtOut) = IdeStore.runSync("/usr/bin/git", ["diff", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
        if okWt && !wtOut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return wtOut }
        let (okSt, stOut) = IdeStore.runSync("/usr/bin/git", ["diff", "--cached", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
        if okSt && !stOut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return stOut }
        let (okPorc, porcOut) = IdeStore.runSync("/usr/bin/git", ["status", "--porcelain", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
        if okPorc && porcOut.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("??") {
            let (_, noIdxOut) = IdeStore.runSync("/usr/bin/git", ["diff", "--no-index", "--", "/dev/null", nm], cwd: dir, pathEnv: "", mergeStderr: false)
            if !noIdxOut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return noIdxOut }
        }
        if allowCommitFallback {
            let (okPrev, prevOut) = IdeStore.runSync("/usr/bin/git", ["diff", "HEAD~1", "HEAD", "--", nm], cwd: dir, pathEnv: "", mergeStderr: false)
            if okPrev && !prevOut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return prevOut }
        }
        return ""
    }

    func loadDiffIfNeeded(projectSlug: String? = nil, baseDir: String? = nil, allowCommitFallback: Bool? = nil) {
        guard let target else { return }
        let commitFallback = allowCommitFallback ?? showDiff
        let slug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? target.projectSlug ?? "", key = "\(slug)|\(target.path)|\(commitFallback ? 1 : 0)"
        if (loadingDiff && diffFetchedKey == key) || (diffFetchedKey == key && !diffText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) { return }
        diffFetchedKey = key; diffSeq += 1; let seq = diffSeq; loadingDiff = true
        let bd = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? target.baseDir ?? ""
        var rel = resolvedPath.isEmpty ? target.path : resolvedPath
        if !bd.isEmpty { let pfx = bd.hasSuffix("/") ? bd : "\(bd)/"; if rel.hasPrefix(pfx) { rel = String(rel.dropFirst(pfx.count)) } }
        let localPath = resolvedLocalFilePath(baseDir: bd.isEmpty ? nil : bd, projectSlug: slug.isEmpty ? nil : slug)
        Task {
            defer { if self.diffSeq == seq { self.loadingDiff = false } }
            var found = ""
            if let lp = localPath {
                found = await Task.detached(priority: .userInitiated) { Self.computeLocalGitDiff(localPath: lp, allowCommitFallback: commitFallback) }.value
            }
            if found.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && localPath == nil {
                var qItems = [URLQueryItem(name: "path", value: target.path), URLQueryItem(name: "diff", value: "1")]
                if !commitFallback { qItems.append(URLQueryItem(name: "working_tree", value: "1")) }
                if !slug.isEmpty { qItems.append(URLQueryItem(name: "project", value: slug)) }
                if !bd.isEmpty { qItems.append(URLQueryItem(name: "base_dir", value: bd)) }
                var fpComps = URLComponents(); fpComps.queryItems = qItems
                if let res = await IdeStore.shared.api("GET", "/api/file-preview?\(fpComps.percentEncodedQuery ?? "")", timeout: 12, idempotent: true, silent: true) as? [String: Any] {
                    if let d = res["diff"] as? String, !d.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { found = d }
                    if self.content.isEmpty, let c = (res["file_content"] as? String ?? res["content"] as? String), !c.isEmpty { self.content = c }
                }
            }
            if found.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, localPath == nil, !slug.isEmpty {
                let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
                var comps = URLComponents(); comps.queryItems = [URLQueryItem(name: "file", value: rel)]
                if let res = await IdeStore.shared.api("GET", "/api/projects/\(enc)/changes?\(comps.percentEncodedQuery ?? "")", timeout: 12, idempotent: true, silent: true) as? [String: Any],
                   let d = res["diff"] as? String, !d.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { found = d }
            }
            guard self.diffSeq == seq else { return }
            if self.diffText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !found.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { self.diffText = found }
        }
    }

    func load(target next: FileViewerTarget, pushHistory: Bool = true, projectSlug: String? = nil, baseDir: String? = nil, inlineDiff: String? = nil, preferDiff: Bool = false) {
        let effSlug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? next.projectSlug
        let effBaseDir = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? next.baseDir
        let cleanInline = inlineDiff?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !loading && error == nil && !content.isEmpty, let cur = target, cur.path == next.path, cur.isServerApiFile == next.isServerApiFile {
            target = next; jumpSeq &+= 1; showDiff = preferDiff
            if !cleanInline.isEmpty { diffText = cleanInline; diffFetchedKey = "\(effSlug ?? "")|\(next.path)" }
            else if [.markdown, .code, .text].contains(kind) { loadDiffIfNeeded(projectSlug: effSlug, baseDir: effBaseDir) }
            return
        }
        if pushHistory, let cur = target, cur != next { history.append(cur); if history.count > 24 { history.removeFirst() } }
        loadTask?.cancel(); loadSeq += 1; let seq = loadSeq
        target = next; displayName = next.name; resolvedPath = next.path; kind = next.kind; sourceLabel = ""; fileSize = 0; content = ""; truncated = false; localURL = nil; remoteRawURL = nil; showRawMarkdown = false; copied = false; error = nil; loading = true
        showDiff = preferDiff; diffText = cleanInline; loadingDiff = false; diffFetchedKey = cleanInline.isEmpty ? "" : "\(effSlug ?? "")|\(next.path)"
        if (preferDiff || [.markdown, .code, .text].contains(next.kind)) && cleanInline.isEmpty { loadDiffIfNeeded(projectSlug: effSlug, baseDir: effBaseDir) }

        loadTask = Task {
            // 1. Check local Mac disk first for immediate zero-latency preview
            if !next.isServerApiFile {
                let candidatePaths: [String] = {
                    if next.path.hasPrefix("/") { return [next.path] }
                    let dirs = [effBaseDir, effSlug.flatMap { IdeStore.shared.resolvedProjectBaseDir(slug: $0) }].compactMap { $0 }.filter { !$0.isEmpty }
                    return dirs.map { URL(fileURLWithPath: $0).appendingPathComponent(next.path).standardized.path }
                }()
                if let locPath = candidatePaths.first(where: { p in
                    var isDir: ObjCBool = false
                    return FileManager.default.fileExists(atPath: p, isDirectory: &isDir) && !isDir.boolValue
                }) {
                    let extKind = FileViewerTarget.classifyKind(ext: next.ext)
                    if extKind == .video || extKind == .audio || extKind == .image || extKind == .pdf {
                        let size = ((try? FileManager.default.attributesOfItem(atPath: locPath))?[.size] as? NSNumber)?.intValue ?? 0
                        self.localURL = URL(fileURLWithPath: locPath)
                        self.resolvedPath = locPath
                        self.sourceLabel = "This Mac"
                        self.fileSize = size
                        self.kind = extKind
                        self.loading = false
                        return
                    }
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
                        if [.markdown, .code, .text].contains(detectedKind) && self.diffText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !self.loadingDiff { self.diffFetchedKey = ""; self.loadDiffIfNeeded(projectSlug: effSlug, baseDir: effBaseDir) }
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
                    if next.isServerApiFile && (next.kind == .video || next.kind == .audio) && ![401, 403, 404].contains(status),
                       let direct = IdeStore.serverFileURL(for: next.path, base: node.base, token: node.token) {
                        self.kind = next.kind; self.sourceLabel = "Hive Files"; self.remoteRawURL = direct; self.loading = false; return
                    }
                    self.error = (obj?["error"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (status == 404 ? "File not found on this Mac or Hive server." : "Couldn’t load file (HTTP \(status)).")
                    self.loading = false; return
                }
                let rawUrlPath = obj["raw_url"] as? String ?? "", serverKind = FileViewerKind(rawValue: (obj["kind"] as? String ?? "").lowercased()) ?? next.kind
                let effRawPath = (next.isServerApiFile && (serverKind == .video || serverKind == .audio) && !rawUrlPath.hasPrefix("/api/files/")) ? next.path : rawUrlPath
                let rawURL = effRawPath.isEmpty ? nil : IdeStore.serverFileURL(for: effRawPath, base: node.base, token: node.token)
                self.displayName = (obj["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? next.name
                self.resolvedPath = (obj["path"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? next.path
                self.fileSize = (obj["size"] as? NSNumber)?.intValue ?? 0
                self.kind = serverKind
                self.content = [.markdown, .code, .text].contains(serverKind) ? (obj["content"] as? String ?? "") : ""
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
                if [.markdown, .code, .text].contains(serverKind) && self.diffText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !self.loadingDiff { self.diffFetchedKey = ""; self.loadDiffIfNeeded(projectSlug: effSlug, baseDir: effBaseDir) }
            } catch {
                guard !Task.isCancelled, seq == self.loadSeq else { return }
                self.error = "Couldn’t reach Hive Server to preview this file."
                self.loading = false
            }
        }
    }
}

enum SyntaxHighlighter {
    private static let kwCol = Color(hex: 0xC4A7F7), tyCol = Color(hex: 0x67D4E8), strCol = Ink.good, numCol = Color(hex: 0xE89262), fnCol = Ink.link, cmtCol = Ink.faint
    private static let commonKw: Set<String> = ["if", "else", "elif", "for", "while", "in", "return", "break", "continue", "switch", "case", "default", "try", "catch", "throw", "throws", "finally", "import", "from", "export", "as", "async", "await", "new", "class", "struct", "enum", "func", "fn", "def", "let", "var", "const", "val", "pub", "private", "public", "static", "mut", "impl", "trait", "protocol", "extension", "type", "interface", "match", "where", "with", "yield", "pass", "raise", "except", "lambda", "and", "or", "not", "is", "do", "end", "module", "package", "guard", "defer", "init", "then", "fi", "done", "esac", "select", "insert", "update", "delete", "create", "alter", "drop", "join", "on", "group", "order", "by", "limit", "having", "into", "values", "set", "distinct", "union", "from", "where", "and", "or", "not", "as", "null", "join", "left", "right", "inner", "outer"]
    private static let litKw: Set<String> = ["true", "false", "nil", "null", "none", "true", "false", "True", "False", "None", "self", "Self", "this", "super", "undefined", "void", "bool", "int", "str", "float", "double", "char", "usize", "isize", "i32", "i64", "u32", "u64", "f64", "string", "number", "boolean", "any", "never", "unknown"]
    private static let hashCmtExts: Set<String> = ["py", "sh", "zsh", "bash", "yaml", "yml", "toml", "rb", "ini", "conf", "dockerfile", "makefile"]

    static func highlightLine(_ line: String, ext rawExt: String) -> AttributedString {
        guard !line.isEmpty else { return AttributedString(" ") }
        let ext = rawExt.lowercased()
        if ["md", "markdown", "mdx"].contains(ext) {
            let trimmed = line.drop(while: { $0 == " " })
            if trimmed.hasPrefix("#") { var a = AttributedString(line); a.foregroundColor = fnCol; return a }
            if trimmed.hasPrefix(">") { var a = AttributedString(line); a.foregroundColor = cmtCol; return a }
        }
        let chars = Array(line), n = chars.count; var out = AttributedString(), i = 0
        func emit(_ s: String, _ c: Color) { var p = AttributedString(s); p.foregroundColor = c; out.append(p) }
        let slashCmt = !["py", "sh", "zsh", "bash", "yaml", "yml", "toml", "rb", "sql", "html", "htm", "xml"].contains(ext)
        while i < n {
            let ch = chars[i]
            if (hashCmtExts.contains(ext) && ch == "#") || (ext == "sql" && ch == "-" && i + 1 < n && chars[i + 1] == "-") || (slashCmt && ch == "/" && i + 1 < n && chars[i + 1] == "/") {
                emit(String(chars[i...]), cmtCol); break
            }
            if ch == "/" && i + 1 < n && chars[i + 1] == "*" {
                var j = i + 2; while j + 1 < n && !(chars[j] == "*" && chars[j + 1] == "/") { j += 1 }
                let end = j + 1 < n ? j + 2 : n; emit(String(chars[i..<end]), cmtCol); i = end; continue
            }
            if (ext == "html" || ext == "htm" || ext == "xml" || ext == "svelte") && ch == "<" {
                if i + 3 < n && chars[i + 1] == "!" && chars[i + 2] == "-" && chars[i + 3] == "-" { emit(String(chars[i...]), cmtCol); break }
                var j = i + 1; while j < n && (chars[j].isLetter || chars[j].isNumber || chars[j] == "/" || chars[j] == "!" || chars[j] == "-") { j += 1 }
                emit(String(chars[i..<j]), tyCol); i = j; continue
            }
            if ch == "\"" || ch == "'" || ch == "`" {
                let q = ch; var j = i + 1
                while j < n { if chars[j] == "\\" && j + 1 < n { j += 2; continue }; if chars[j] == q { j += 1; break }; j += 1 }
                var nextNon = j; while nextNon < n && chars[nextNon] == " " { nextNon += 1 }
                let isJsonKey = (ext == "json" || ext == "yaml" || ext == "yml") && nextNon < n && chars[nextNon] == ":"
                emit(String(chars[i..<j]), isJsonKey ? fnCol : strCol); i = j; continue
            }
            if ch == "@" {
                var j = i + 1; while j < n && (chars[j].isLetter || chars[j].isNumber || chars[j] == "_" || chars[j] == ".") { j += 1 }
                if j > i + 1 { emit(String(chars[i..<j]), tyCol); i = j; continue }
            }
            if ch.isNumber && (i == 0 || (!chars[i - 1].isLetter && chars[i - 1] != "_")) {
                var j = i + 1; while j < n && (chars[j].isNumber || chars[j] == "." || chars[j] == "_" || chars[j] == "x" || chars[j] == "X" || ("a"..."f").contains(chars[j].lowercased())) { j += 1 }
                emit(String(chars[i..<j]), numCol); i = j; continue
            }
            if ch.isLetter || ch == "_" {
                var j = i + 1; while j < n && (chars[j].isLetter || chars[j].isNumber || chars[j] == "_" || chars[j] == "-") { j += 1 }
                let word = String(chars[i..<j]), low = word.lowercased()
                var k = j; while k < n && chars[k] == " " { k += 1 }
                let isCall = k < n && chars[k] == "(", isKey = (ext == "yaml" || ext == "yml" || ext == "toml" || ext == "css" || ext == "scss") && k < n && chars[k] == ":"
                let col: Color = commonKw.contains(ext == "sql" ? low : word) ? kwCol : (litKw.contains(word) ? tyCol : (isKey ? fnCol : (isCall ? fnCol : (word.first?.isUppercase == true ? tyCol : Ink.text))))
                emit(word, col); i = j; continue
            }
            var j = i + 1; while j < n && !chars[j].isLetter && !chars[j].isNumber && !["_", "\"", "'", "`", "#", "/", "-", "@", "<"].contains(String(chars[j])) { j += 1 }
            emit(String(chars[i..<j]), Ink.muted); i = j
        }
        return out
    }
    static func highlightNS(_ text: String, ext: String) -> NSAttributedString {
        let out = NSMutableAttributedString()
        let baseFont = NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular)
        let ps = NSMutableParagraphStyle(); ps.lineSpacing = 4
        let lines = text.components(separatedBy: "\n")
        for (idx, ln) in lines.enumerated() {
            let a = highlightLine(ln, ext: ext)
            for run in a.runs {
                let s = String(a[run.range].characters)
                let col = NSColor(run.foregroundColor ?? Ink.text)
                out.append(NSAttributedString(string: s, attributes: [.font: baseFont, .foregroundColor: col, .paragraphStyle: ps]))
            }
            if idx + 1 < lines.count { out.append(NSAttributedString(string: "\n", attributes: [.font: baseFont, .paragraphStyle: ps])) }
        }
        return out
    }
}

private struct FileViewerCodeView: NSViewRepresentable {
    let text: String; var ext: String = ""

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
        tv.textStorage?.setAttributedString(text.count <= 450_000 ? SyntaxHighlighter.highlightNS(text, ext: ext) : {
            let ps = NSMutableParagraphStyle(); ps.lineSpacing = 4
            return NSAttributedString(string: text, attributes: [.font: NSFont.monospacedSystemFont(ofSize: 12.5, weight: .regular), .foregroundColor: NSColor(Ink.text), .paragraphStyle: ps])
        }())
    }
}

private struct FileViewerWebView: NSViewRepresentable {
    let localURL: URL?
    let remoteURL: URL?

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.websiteDataStore = TaskDashboard.sharedMediaDataStore
        cfg.mediaTypesRequiringUserActionForPlayback = []
        if #available(macOS 12.3, *) { cfg.preferences.isElementFullscreenEnabled = true }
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

struct FileViewerMediaView: View {
    let localURL: URL?; let remoteURL: URL?; let fileName: String; let isAudio: Bool; var onOpenExternal: () -> Void = {}
    private enum Phase: Equatable { case streaming, downloading(Double?), localFallback(URL), failed(String) }
    @State private var phase: Phase = .streaming; @State private var retrySeq = 0; @State private var cachedURL: URL?
    private var sourceKey: String { "\(localURL?.path ?? remoteURL?.absoluteString ?? "")|\(retrySeq)" }
    private var downloadKey: String { if case .downloading = phase { return sourceKey }; return "" }

    var body: some View {
        ZStack {
            switch phase {
            case .streaming:
                MediaPlayerRepresentable(localURL: localURL, remoteURL: remoteURL, fileName: fileName, isAudio: isAudio, reloadToken: retrySeq) { err in
                    phase = (localURL == nil && remoteURL != nil) ? .downloading(nil) : .failed(err)
                }.frame(height: isAudio ? 44 : nil)
            case .localFallback(let url):
                MediaPlayerRepresentable(localURL: url, remoteURL: nil, fileName: fileName, isAudio: isAudio, reloadToken: retrySeq) { phase = .failed($0) }.frame(height: isAudio ? 44 : nil)
            case .downloading(let p):
                VStack(spacing: 10) {
                    Spinner()
                    Text(p.map { "Loading \(isAudio ? "audio" : "video")… \(Int(($0 * 100).rounded()))%" } ?? "Loading \(isAudio ? "audio" : "video")…").font(Ink.metaFont).foregroundStyle(Ink.muted)
                    if let p { GeometryReader { g in ZStack(alignment: .leading) { Capsule().fill(Ink.line); Capsule().fill(Ink.honey).frame(width: max(6, g.size.width * CGFloat(p))) } }.frame(width: 160, height: 4) }
                }.padding(20).frame(maxWidth: .infinity, maxHeight: isAudio ? nil : .infinity)
            case .failed(let msg):
                VStack(spacing: 10) {
                    Image(systemName: isAudio ? "waveform.slash" : "play.slash").font(.system(size: 22)).foregroundStyle(Ink.faint)
                    Text("Couldn’t play \(isAudio ? "audio" : "video") inline.").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                    Text(msg).font(Ink.metaFont).foregroundStyle(Ink.muted).multilineTextAlignment(.center).lineLimit(3).frame(maxWidth: 360)
                    HStack(spacing: 8) {
                        Button("Retry") { retrySeq += 1; phase = .streaming }.buttonStyle(Pill(primary: true))
                        Button("Open in Default App") { if let cachedURL, FileManager.default.fileExists(atPath: cachedURL.path) { NSWorkspace.shared.open(cachedURL) } else { onOpenExternal() } }.buttonStyle(Pill())
                    }
                }.padding(24).frame(maxWidth: .infinity, maxHeight: isAudio ? nil : .infinity)
            }
        }
        .onChange(of: sourceKey) { _, _ in resetPhase() }.onAppear { resetPhase() }
        .task(id: downloadKey) {
            guard !downloadKey.isEmpty, let remoteURL else { return }
            do {
                let url = try await Self.downloadToCache(remoteURL: remoteURL, fileName: fileName, forceRefresh: retrySeq > 0) { frac in Task { @MainActor in if case .downloading = phase { phase = .downloading(frac) } } }
                guard !Task.isCancelled else { return }; cachedURL = url; phase = .localFallback(url)
            } catch is CancellationError {} catch { if !Task.isCancelled { phase = .failed(error.localizedDescription) } }
        }
    }

    private func resetPhase() {
        cachedURL = nil; guard localURL == nil, let remoteURL else { phase = .streaming; return }
        if retrySeq == 0, let existing = Self.existingCachedFile(remoteURL: remoteURL, fileName: fileName) { cachedURL = existing; phase = .localFallback(existing); return }
        let ext = Self.mediaExtension(forPathOrURL: fileName) ?? Self.mediaExtension(forPathOrURL: remoteURL.path) ?? ""
        phase = ["webm", "ogv", "ogg"].contains(ext) ? .downloading(nil) : .streaming
    }
    static func mediaExtension(forPathOrURL value: String) -> String? {
        let ext = ((value.split(separator: "?", maxSplits: 1).first.map(String.init) ?? value) as NSString).pathExtension.lowercased(); return ext.isEmpty ? nil : ext
    }
    static func mimeType(forPathOrURL value: String) -> String? {
        switch mediaExtension(forPathOrURL: value) ?? "" {
        case "mp4": "video/mp4"; case "m4v": "video/x-m4v"; case "mov": "video/quicktime"; case "webm": "video/webm"; case "ogv": "video/ogg"
        case "mp3": "audio/mpeg"; case "m4a": "audio/mp4"; case "wav": "audio/wav"; case "ogg": "audio/ogg"; case "flac": "audio/flac"; case "aac": "audio/aac"
        default: nil
        }
    }
    static func urlWithoutKeyQuery(_ url: URL) -> URL {
        guard var comps = URLComponents(url: url, resolvingAgainstBaseURL: false), let items = comps.queryItems, items.contains(where: { $0.name == "key" }) else { return url }
        let filtered = items.filter { $0.name != "key" }; comps.queryItems = filtered.isEmpty ? nil : filtered; return comps.url ?? url
    }
    static func cacheFileURL(remoteURL: URL, fileName: String) -> URL {
        var h: UInt64 = 14695981039346656037; for b in urlWithoutKeyQuery(remoteURL).absoluteString.utf8 { h ^= UInt64(b); h = h &* 1099511628211 }
        let safe = (fileName.isEmpty ? remoteURL.lastPathComponent : fileName).replacingOccurrences(of: "/", with: "_").trimmingCharacters(in: .whitespacesAndNewlines)
        return FileManager.default.temporaryDirectory.appendingPathComponent("hive-media-cache", isDirectory: true).appendingPathComponent("\(String(format: "%016llx", h))-\(safe.isEmpty ? "media.mp4" : safe)")
    }
    private static func existingCachedFile(remoteURL: URL, fileName: String) -> URL? {
        let u = cacheFileURL(remoteURL: remoteURL, fileName: fileName); return (((try? FileManager.default.attributesOfItem(atPath: u.path))?[.size] as? NSNumber)?.int64Value ?? 0) > 0 ? u : nil
    }
    static func parseContentRangeTotal(_ header: String?) -> Int64? {
        guard let raw = header?.trimmingCharacters(in: .whitespacesAndNewlines), let slash = raw.lastIndex(of: "/") else { return nil }
        let tail = String(raw[raw.index(after: slash)...]).trimmingCharacters(in: .whitespaces); return tail == "*" ? nil : Int64(tail)
    }
    static func downloadToCache(remoteURL: URL, fileName: String, forceRefresh: Bool, onProgress: @escaping @Sendable (Double?) -> Void) async throws -> URL {
        if !forceRefresh, let existing = existingCachedFile(remoteURL: remoteURL, fileName: fileName) { return existing }
        let token = await MainActor.run { IdeStore.shared.node?.token ?? "" }, reqURL = token.isEmpty ? remoteURL : urlWithoutKeyQuery(remoteURL)
        let dest = cacheFileURL(remoteURL: remoteURL, fileName: fileName), dir = dest.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let part = dir.appendingPathComponent("\(UUID().uuidString).part"); FileManager.default.createFile(atPath: part.path, contents: nil); defer { try? FileManager.default.removeItem(at: part) }
        let fh = try FileHandle(forWritingTo: part); defer { try? fh.close() }; let chunkBytes: Int64 = 4 * 1024 * 1024; var offset: Int64 = 0, totalBytes: Int64? = nil
        while true {
            try Task.checkCancellation(); var req = URLRequest(url: reqURL, timeoutInterval: 60)
            if !token.isEmpty { req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }; req.setValue("bytes=\(offset)-\(offset + chunkBytes - 1)", forHTTPHeaderField: "Range")
            let (data, resp) = try await URLSession.shared.data(for: req); let http = resp as? HTTPURLResponse, status = http?.statusCode ?? 0
            if status == 200 { if offset > 0 { try fh.truncate(atOffset: 0) }; try fh.write(contentsOf: data); onProgress(1.0); break }
            else if status == 206 {
                guard !data.isEmpty else { throw NSError(domain: "HiveMedia", code: 206, userInfo: [NSLocalizedDescriptionKey: "Empty media chunk received."]) }
                if let t = parseContentRangeTotal(http?.value(forHTTPHeaderField: "Content-Range")) { totalBytes = t }
                try fh.write(contentsOf: data); offset += Int64(data.count)
                if let t = totalBytes { onProgress(min(1.0, Double(offset) / Double(max(1, t)))); if offset >= t { break } } else if Int64(data.count) < chunkBytes { break }
            } else if status == 416 && offset > 0 { break }
            else { throw NSError(domain: "HiveMedia", code: status, userInfo: [NSLocalizedDescriptionKey: status == 404 ? "Media file not found on server." : "Server returned HTTP \(status)."]) }
        }
        try fh.close(); try? FileManager.default.removeItem(at: dest); try FileManager.default.moveItem(at: part, to: dest); return dest
    }
}

private struct MediaPlayerRepresentable: NSViewRepresentable {
    let localURL: URL?; let remoteURL: URL?; let fileName: String; let isAudio: Bool; let reloadToken: Int; let onFailure: (String) -> Void
    func makeCoordinator() -> Coordinator { Coordinator(onFailure: onFailure) }
    func makeNSView(context: Context) -> AVPlayerView { let pv = AVPlayerView(); pv.controlsStyle = .inline; pv.showsFullScreenToggleButton = !isAudio; pv.showsSharingServiceButton = false; load(pv, context: context); return pv }
    func updateNSView(_ pv: AVPlayerView, context: Context) { pv.showsFullScreenToggleButton = !isAudio; load(pv, context: context) }
    static func dismantleNSView(_ pv: AVPlayerView, coordinator: Coordinator) { coordinator.invalidate(); pv.player?.pause(); pv.player = nil; coordinator.loadedKey = "" }
    private func load(_ pv: AVPlayerView, context: Context) {
        let coord = context.coordinator; coord.onFailure = onFailure
        let rawKey = localURL?.path ?? remoteURL?.absoluteString ?? "", key = rawKey.isEmpty ? "" : "\(rawKey)|\(reloadToken)"
        guard !key.isEmpty, coord.loadedKey != key else { return }; coord.loadedKey = key; coord.invalidate(); pv.player?.pause()
        let item: AVPlayerItem
        if let localURL { item = AVPlayerItem(url: localURL) }
        else if let remoteURL {
            let token = IdeStore.shared.node?.token ?? "", authURL = token.isEmpty ? remoteURL : FileViewerMediaView.urlWithoutKeyQuery(remoteURL); var opts: [String: Any] = [:]
            if !token.isEmpty { opts["AVURLAssetHTTPHeaderFieldsKey"] = ["Authorization": "Bearer \(token)"] }
            if #available(macOS 14.0, *), let mime = FileViewerMediaView.mimeType(forPathOrURL: fileName) ?? FileViewerMediaView.mimeType(forPathOrURL: authURL.path) { opts[AVURLAssetOverrideMIMETypeKey] = mime }
            item = AVPlayerItem(asset: AVURLAsset(url: authURL, options: opts.isEmpty ? nil : opts))
        } else { return }
        coord.statusObservation = item.observe(\.status, options: [.initial, .new]) { [weak coord] obs, _ in
            guard obs.status == .failed else { return }; let msg = obs.error?.localizedDescription ?? "Media playback failed."
            DispatchQueue.main.async { guard let coord, coord.loadedKey == key else { return }; coord.onFailure(msg) }
        }
        pv.player = AVPlayer(playerItem: item)
    }
    final class Coordinator {
        var loadedKey = ""; var statusObservation: NSKeyValueObservation?; var onFailure: (String) -> Void
        init(onFailure: @escaping (String) -> Void) { self.onFailure = onFailure }; func invalidate() { statusObservation?.invalidate(); statusObservation = nil }
    }
}

private struct FileViewerImageView: View {
    let localURL: URL?
    let remoteURL: URL?
    let name: String
    @State private var image: NSImage?
    @State private var failed = false

    private var loadKey: String { localURL?.path ?? remoteURL?.absoluteString ?? "" }

    var body: some View {
        ScrollView {
            VStack(spacing: 12) {
                if let image {
                    Button {
                        if let src = localURL?.absoluteString ?? remoteURL?.absoluteString {
                            ImageLightboxPanel.shared.openSource(src)
                        }
                    } label: {
                        Image(nsImage: image)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: .infinity, maxHeight: 540)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Open full size image")
                    Text(name).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1)
                } else if failed {
                    Text("Could not load image preview.").font(Ink.metaFont).foregroundStyle(Ink.faint)
                } else {
                    Spinner().padding(24)
                }
            }.padding(16).frame(maxWidth: .infinity)
        }
        .task(id: loadKey) {
            image = nil
            failed = false
            if let localURL, let img = NSImage(contentsOf: localURL) {
                image = img
                return
            }
            guard let remoteURL else { failed = true; return }
            var req = URLRequest(url: remoteURL, timeoutInterval: 20)
            if let token = IdeStore.shared.node?.token, !token.isEmpty {
                req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
            }
            if let (data, resp) = try? await URLSession.shared.data(for: req),
               (resp as? HTTPURLResponse)?.statusCode == 200,
               let img = NSImage(data: data) {
                image = img
            } else {
                failed = true
            }
        }
    }
}

struct FileViewerContentView: View {
    @ObservedObject var model: FileViewerModel
    var embedded = false, projectSlug: String? = nil
    let onClose: () -> Void, onOpenLink: (String) -> Void
    var onShowFilesList: (() -> Void)? = nil, onOpenBreadcrumbDir: ((String) -> Void)? = nil, onQuote: ((String) -> Void)? = nil
    @State private var showFind = false; @State private var findQuery = ""; @State private var jumpTrigger = 0
    @State private var activeChangeIndex = 0; @State private var changeJumpTrigger = 0

    private var canSearch: Bool { !model.loading && model.error == nil && [.markdown, .code, .text].contains(model.kind) && !model.content.isEmpty }
    private var findLineRange: ClosedRange<Int>? { let t = findQuery.trimmingCharacters(in: .whitespacesAndNewlines); return t.hasPrefix(":") ? TraceCraftHelpers.parseLineAnchor(t) : nil }
    private var activeLineRange: ClosedRange<Int>? { findLineRange ?? TraceCraftHelpers.parseLineAnchor(model.target?.anchor) }
    private var inlineDiffResult: UnifiedInlineDiff.Result {
        UnifiedInlineDiff.buildRows(fullContent: model.content, unifiedDiff: model.diffText, fileName: model.displayName, path: model.resolvedPath.isEmpty ? (model.target?.path ?? "") : model.resolvedPath)
    }
    private var findMatchCount: Int {
        guard findLineRange == nil else { return 0 }
        let q = findQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); guard !q.isEmpty else { return 0 }
        return model.content.components(separatedBy: "\n").reduce(0) { $0 + ($1.lowercased().contains(q) ? 1 : 0) }
    }
    private var breadcrumbSegments: [String] {
        var raw = model.resolvedPath.isEmpty ? (model.target?.path ?? model.displayName) : model.resolvedPath
        if let bd = model.target?.baseDir, !bd.isEmpty { let norm = bd.hasSuffix("/") ? bd : "\(bd)/"; if raw.hasPrefix(norm) { raw = String(raw.dropFirst(norm.count)) } }
        if raw.hasPrefix("/") { raw = (raw as NSString).abbreviatingWithTildeInPath }
        let segs = raw.split(separator: "/").map(String.init).filter { !$0.isEmpty }
        return segs.count > 4 ? (["…"] + Array(segs.suffix(3))) : segs
    }

    private func sendQuote(_ snippet: String) {
        if let onQuote { onQuote(snippet) } else { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(snippet, forType: .string); IdeStore.shared.flash("Copied quote") }
    }

    var body: some View {
        let diffRes = inlineDiffResult
        VStack(spacing: 0) {
            headerBar(diffRes); Hair()
            if showFind && canSearch { findBar; Hair() }
            bodyArea(diffRes)
        }.background(Ink.bg).frame(maxWidth: .infinity, maxHeight: .infinity)
            .onChange(of: model.resolvedPath) { _, _ in activeChangeIndex = 0 }
    }

    private var findBar: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Ink.faint)
            TextField("Search or :line…", text: $findQuery).textFieldStyle(.plain).font(Ink.metaFont).foregroundStyle(Ink.text)
                .onSubmit { if findLineRange != nil { jumpTrigger += 1 } }.onChange(of: findLineRange) { _, next in if next != nil { jumpTrigger += 1 } }
            if let lr = findLineRange {
                Text(lr.lowerBound == lr.upperBound ? "Line \(lr.lowerBound)" : "Lines \(lr.lowerBound)–\(lr.upperBound)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.honey)
                Button { findQuery = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()).handCursor().help("Clear")
            } else if !findQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let cnt = findMatchCount
                Text("\(cnt) \(cnt == 1 ? "line" : "lines")").font(Ink.metaFont.monospacedDigit()).foregroundStyle(cnt > 0 ? Ink.honey : Ink.faint)
                Button { findQuery = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()).handCursor().help("Clear search")
            }
        }.padding(.horizontal, 12).frame(height: 30).background(Ink.side)
    }

    private func headerBar(_ diffRes: UnifiedInlineDiff.Result) -> some View {
        let crumbs = breadcrumbSegments, dirPrefix = crumbs.count > 1 ? crumbs.dropLast().joined(separator: "/") + "/" : ""
        let changeCount = diffRes.changeRowIds.count
        return HStack(spacing: embedded ? 6 : 8) {
            if !embedded { Spacer().frame(width: 58) }
            if !model.history.isEmpty {
                Button { model.goBack() } label: { Image(systemName: "chevron.left").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 30, height: 30).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Back")
            }
            HStack(spacing: 4) {
                if !dirPrefix.isEmpty { Text(dirPrefix).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.head) }
                FileTypeIcon(path: model.resolvedPath.isEmpty ? model.displayName : model.resolvedPath, size: 13)
                Text(model.displayName.isEmpty ? "File" : model.displayName).font(embedded ? Ink.bodyFont(.medium) : Ink.subheadFont).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                if diffRes.added > 0 { Text("+\(diffRes.added)").font(mono(11)).foregroundStyle(Ink.good).fixedSize() }
                if diffRes.removed > 0 { Text("-\(diffRes.removed)").font(mono(11)).foregroundStyle(Ink.alert).fixedSize() }
            }.help(model.resolvedPath)
            Spacer(minLength: 4)
            if changeCount > 0 {
                HStack(spacing: 2) {
                    let displayIdx = ((activeChangeIndex % changeCount) + changeCount) % changeCount + 1
                    Text("\(displayIdx)/\(changeCount)").font(mono(10.5).monospacedDigit()).foregroundStyle(Ink.faint).padding(.horizontal, 4)
                    Button { activeChangeIndex -= 1; changeJumpTrigger += 1 } label: {
                        Image(systemName: "chevron.up").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 22, height: 22).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor().help("Previous change")
                    Button { activeChangeIndex += 1; changeJumpTrigger += 1 } label: {
                        Image(systemName: "chevron.down").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 22, height: 22).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor().help("Next change")
                }.padding(.horizontal, 3).background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
            }
            OverflowMenuButton(help: "File actions") { close in
                if model.localURL != nil { DarkPopoverRow(title: "Reveal in Finder", icon: "folder") { model.revealInFinder(); close() } }
                if model.localURL != nil || model.remoteRawURL != nil { DarkPopoverRow(title: model.openingExternal ? "Opening…" : "Open in Editor", icon: "arrow.up.forward.app", disabled: model.openingExternal) { model.openInEditor(); close() } }
                if !model.resolvedPath.isEmpty { DarkPopoverRow(title: "Copy path", icon: "doc.on.doc") { model.copyPath(); close() } }
                if model.localURL != nil || model.remoteRawURL != nil || !model.content.isEmpty { DarkPopoverRow(title: "Download", icon: "arrow.down.circle") { model.downloadFile(); close() } }
                if let onShowFilesList { DarkPopoverRow(title: "Project files", icon: "folder.badge.gearshape") { onShowFilesList(); close() } }
                if canSearch { DarkPopoverRow(title: "Jump to line", icon: "number") { showFind = true; if findQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { findQuery = ":" }; close() } }
                if model.kind == .markdown && !model.loading && model.error == nil { DarkPopoverRow(title: model.showRawMarkdown ? "Show rendered Markdown" : "Show source & inline diff", icon: "doc.plaintext") { model.showRawMarkdown.toggle(); close() } }
                if !model.content.isEmpty { DarkPopoverRow(title: model.copied ? "Copied" : "Copy contents", icon: "doc.on.clipboard") { model.copyContent(); close() } }
                if model.localURL != nil || model.remoteRawURL != nil { DarkPopoverRow(title: "Open in Default App", icon: "arrow.up.right.square", disabled: model.openingExternal) { model.openInExternalApp(); close() } }
            }
            if !embedded {
                Button("Esc", action: onClose).buttonStyle(HandPlain()).handCursor().font(mono(12)).foregroundStyle(Ink.muted).padding(.horizontal, 9).frame(height: 30)
                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line)).help("Close file viewer (Esc)")
            }
        }.padding(.horizontal, embedded ? 12 : 16).padding(.vertical, embedded ? 7 : 9).background(Ink.card)
    }

    @ViewBuilder private func bodyArea(_ diffRes: UnifiedInlineDiff.Result) -> some View {
        let fileExt = model.target?.ext.isEmpty == false ? model.target!.ext : ((model.resolvedPath as NSString).pathExtension.lowercased())
        let displayPath = model.resolvedPath.isEmpty ? model.displayName : model.resolvedPath
        if model.loading && diffRes.rows.isEmpty {
            VStack(spacing: 10) { Spinner(); Text("Loading \(model.displayName)…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let err = model.error {
            if !diffRes.rows.isEmpty {
                UnifiedInlineDiffLinesView(result: diffRes, path: displayPath, query: findLineRange == nil ? findQuery : "", ext: fileExt, highlightRange: activeLineRange, jumpTrigger: jumpTrigger + model.jumpSeq, activeChangeIndex: activeChangeIndex, changeJumpTrigger: changeJumpTrigger, autoJumpToFirstChange: true, onQuote: { sendQuote($0) })
            } else {
                VStack(spacing: 12) {
                    Image(systemName: "doc.questionmark").font(.system(size: 24)).foregroundStyle(Ink.faint)
                    Text(err).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).multilineTextAlignment(.center)
                    if !model.resolvedPath.isEmpty { Text(model.resolvedPath).font(mono(12)).foregroundStyle(Ink.faint).textSelection(.enabled).multilineTextAlignment(.center).padding(.horizontal, 24) }
                    HStack(spacing: 8) {
                        Button("Retry") { model.reload() }.buttonStyle(Pill(primary: true))
                        if !model.resolvedPath.isEmpty { Button(model.copied ? "Copied path" : "Copy path") { model.copyPath() }.buttonStyle(Pill()) }
                    }
                }.padding(32).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } else {
            VStack(spacing: 0) {
                if model.truncated {
                    HStack(spacing: 8) {
                        Text("Showing first 1.5 MB of \(FileViewerTarget.formatBytes(model.fileSize)).").font(Ink.metaFont).foregroundStyle(Ink.muted); Spacer()
                        if model.localURL != nil || model.remoteRawURL != nil { Button("Open full file") { model.openInExternalApp() }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.link) }
                    }.padding(.horizontal, 20).padding(.vertical, 7).background(Ink.card); Hair()
                }
                switch model.kind {
                case .markdown where !model.showRawMarkdown && diffRes.changeRowIds.isEmpty && findQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && activeLineRange == nil:
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) { RichOutcomeView(markdown: model.content, baseDir: model.parentDir, projectSlug: projectSlug ?? model.target?.projectSlug, onQuote: { sendQuote($0) }, onOpenLink: onOpenLink) }
                            .padding(.horizontal, embedded ? 16 : 32).padding(.vertical, embedded ? 14 : 24)
                            .frame(maxWidth: embedded ? .infinity : 780, alignment: .leading).frame(maxWidth: .infinity, alignment: embedded ? .leading : .center)
                    }.scrollIndicators(.never)
                case .markdown, .code, .text:
                    let qActive = !findQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    if !diffRes.changeRowIds.isEmpty || qActive || activeLineRange != nil || model.content.count <= 160_000 {
                        UnifiedInlineDiffLinesView(result: diffRes, path: displayPath, query: findLineRange == nil ? findQuery : "", ext: fileExt, highlightRange: activeLineRange, jumpTrigger: jumpTrigger + model.jumpSeq, activeChangeIndex: activeChangeIndex, changeJumpTrigger: changeJumpTrigger, autoJumpToFirstChange: model.showDiff, onQuote: { sendQuote($0) })
                    } else { FileViewerCodeView(text: model.content, ext: fileExt) }
                case .pdf, .html: FileViewerWebView(localURL: model.localURL, remoteURL: model.remoteRawURL)
                case .image: FileViewerImageView(localURL: model.localURL, remoteURL: model.remoteRawURL, name: model.displayName)
                case .video: FileViewerMediaView(localURL: model.localURL, remoteURL: model.remoteRawURL, fileName: model.displayName, isAudio: false, onOpenExternal: { model.openInExternalApp() }).frame(maxWidth: .infinity, maxHeight: .infinity).background(Color.black)
                case .audio:
                    VStack(spacing: 16) {
                        Image(systemName: "waveform").font(.system(size: 28)).foregroundStyle(Ink.honey); Text(model.displayName).font(Ink.subheadFont).foregroundStyle(Ink.text).lineLimit(1)
                        FileViewerMediaView(localURL: model.localURL, remoteURL: model.remoteRawURL, fileName: model.displayName, isAudio: true, onOpenExternal: { model.openInExternalApp() }).padding(.horizontal, 16)
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                case .binary:
                    VStack(spacing: 12) {
                        Image(systemName: "doc").font(.system(size: 28)).foregroundStyle(Ink.faint); Text(model.displayName).font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Text("Binary file (\(FileViewerTarget.formatBytes(model.fileSize)))").font(Ink.metaFont).foregroundStyle(Ink.faint)
                        HStack(spacing: 8) {
                            if model.localURL != nil || model.remoteRawURL != nil { Button("Open in App") { model.openInExternalApp() }.buttonStyle(Pill(primary: true)) }
                            if model.localURL != nil { Button("Reveal in Finder") { model.revealInFinder() }.buttonStyle(Pill()) }
                        }
                    }.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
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

extension TaskOutcomeRevision {
    private static func normRevText(_ raw: String) -> String {
        var s = raw.lowercased()
        s = s.replacingOccurrences(of: #"/api/files/\d+[^\s)\]"']*"#, with: "/api/files/file", options: .regularExpression)
        s = s.replacingOccurrences(of: #"\b[0-9a-f]{7,40}\b"#, with: "sha", options: .regularExpression)
        s = s.replacingOccurrences(of: #"\[[rm]\d+\]"#, with: " ", options: .regularExpression)
        let scalars = s.unicodeScalars.map { CharacterSet.punctuationCharacters.contains($0) ? Character(" ") : Character($0) }
        let collapsed = String(scalars).replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
        return collapsed.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func isRedundantRevision(_ older: TaskOutcomeRevision, against newer: TaskOutcomeRevision) -> Bool {
        let oldHtml = older.outcomeHtml.trimmingCharacters(in: .whitespacesAndNewlines)
        let newHtml = newer.outcomeHtml.trimmingCharacters(in: .whitespacesAndNewlines)
        if !oldHtml.isEmpty && oldHtml != newHtml { return false }
        let oldDiff = older.outcomeDiff.trimmingCharacters(in: .whitespacesAndNewlines)
        let newDiff = newer.outcomeDiff.trimmingCharacters(in: .whitespacesAndNewlines)
        if !oldDiff.isEmpty && oldDiff != newDiff { return false }
        let oldNeed = older.need.trimmingCharacters(in: .whitespacesAndNewlines)
        if older.status.lowercased() == "needs" && !oldNeed.isEmpty {
            let normOldNeed = normRevText(oldNeed)
            let normNewOut = normRevText(newer.outcome)
            let normNewNeed = normRevText(newer.need)
            if !normOldNeed.isEmpty && !normNewOut.contains(normOldNeed) && !normNewNeed.contains(normOldNeed) { return false }
        }
        let oldNorm = normRevText(older.outcome)
        if oldNorm.isEmpty { return true }
        let newNorm = normRevText(newer.outcome)
        if oldNorm == newNorm { return true }
        let oldTokens = Set(oldNorm.split(separator: " ").map(String.init).filter { $0.count >= 3 })
        let newTokens = Set(newNorm.split(separator: " ").map(String.init).filter { $0.count >= 3 })
        guard !oldTokens.isEmpty && !newTokens.isEmpty else { return false }
        let inter = oldTokens.intersection(newTokens).count
        let union = oldTokens.union(newTokens).count
        let jaccard = Double(inter) / Double(max(1, union))
        let overlapOldInNew = Double(inter) / Double(oldTokens.count)
        return (jaccard >= 0.48 && overlapOldInNew >= 0.60) || overlapOldInNew >= 0.85
    }

    static func deduplicateHistory(_ history: [TaskOutcomeRevision]) -> [TaskOutcomeRevision] {
        guard history.count > 1 else { return history }
        var keptRev: [TaskOutcomeRevision] = []
        for cand in history.reversed() {
            if keptRev.isEmpty { keptRev.append(cand); continue }
            if !keptRev.contains(where: { isRedundantRevision(cand, against: $0) }) { keptRev.append(cand) }
        }
        let chrono = Array(keptRev.reversed())
        return chrono.enumerated().map { idx, r in
            let nextRev: Int = idx + 1
            return TaskOutcomeRevision(
                id: r.id, rev: nextRev, at: r.at, status: r.status, why: r.why, need: r.need,
                outcome: r.outcome, outcomeHtml: r.outcomeHtml, outcomeDiff: r.outcomeDiff, isCurrent: r.isCurrent
            )
        }
    }
}
