import AppKit
import Foundation
import SwiftUI
// MARK: - Unified Continuous-Selection Markdown (Headings, Lists, Code & Native NSTextTable) + Rich Multi-Format Task Outcomes
enum UnifiedMarkdownBuilder {
    private static let bodyFont = NSFont(name: "Inter", size: 13.5) ?? NSFont.systemFont(ofSize: 13.5)
    private static let boldFont = NSFont(name: "Inter-SemiBold", size: 13.5) ?? NSFont.systemFont(ofSize: 13.5, weight: .semibold)
    private static let monoFont = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
    private static let fgColor = NSColor(Ink.text), mutedColor = NSColor(Ink.muted), linkColor = NSColor(Ink.link)
    private static let fileTintBg = NSColor(Ink.honey).withAlphaComponent(0.11), codeBg = NSColor(Ink.hover).withAlphaComponent(0.75)
    private static let blockBg = NSColor(Ink.card), headBg = NSColor(Ink.hover), borderColor = NSColor(Ink.line)
    private static let ruleCiteRe = try? NSRegularExpression(pattern: #"(?<![A-Za-z0-9_/:.-])R(\d{1,5})(?![A-Za-z0-9_-])"#)
    private static let ruleCodeRe = try? NSRegularExpression(pattern: #"^\[?R(\d{1,5})\]?$"#)
    private static let taskUrlRe = try? NSRegularExpression(pattern: #"hive://tasks?/(\d+)/?(?:\?log=\d+)?"#, options: [.caseInsensitive])
    private static func isTableRow(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        return t.hasPrefix("|") && t.hasSuffix("|") && t.filter({ $0 == "|" }).count >= 2
    }
    private static func isTableSep(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard isTableRow(t) else { return false }
        let cells = t.trimmingCharacters(in: CharacterSet(charactersIn: "|")).components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
        return !cells.isEmpty && cells.allSatisfy { !$0.isEmpty && $0.allSatisfy({ $0 == "-" || $0 == ":" }) }
    }
    private static func splitCells(_ line: String) -> [String] {
        var t = line.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("|") { t.removeFirst() }
        if t.hasSuffix("|") { t.removeLast() }
        return t.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }
    private static func resolveLinkDestination(_ rawHref: String, baseDir: String?, projectSlug: String? = nil) -> URL? {
        var href = rawHref.trimmingCharacters(in: .whitespacesAndNewlines)
        if href.hasPrefix("<") && href.hasSuffix(">") && href.count > 2 {
            href = String(href.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !href.isEmpty else { return nil }
        let low = href.lowercased()
        let hasScheme = low.hasPrefix("hive://") || low.hasPrefix("file://") || low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:")
        let isAbsolute = href.hasPrefix("/api/files/") || href.hasPrefix("/app/") || href.hasPrefix("~/")
            || ["/Users/", "/home/", "/var/", "/tmp/", "/private/", "/opt/"].contains(where: { href.hasPrefix($0) })
        if !hasScheme && !isAbsolute {
            guard !href.hasPrefix("#"), !href.contains("://") else { return nil }
            if let baseDir, !baseDir.isEmpty {
                let parts = href.split(separator: "#", maxSplits: 1)
                let rel = String(parts[0]).removingPercentEncoding ?? String(parts[0])
                let resolved = URL(fileURLWithPath: baseDir).appendingPathComponent(rel).standardized
                if FileManager.default.fileExists(atPath: resolved.path) || (projectSlug ?? "").isEmpty {
                    if parts.count > 1 {
                        var comps = URLComponents(url: resolved, resolvingAgainstBaseURL: false)
                        comps?.fragment = String(parts[1])
                        return comps?.url ?? resolved
                    }
                    return resolved
                }
            }
            if let slug = projectSlug, !slug.isEmpty {
                return FileMentionLinker.fileURL(for: href, projectSlug: slug, baseDir: baseDir)
            }
            return nil
        }
        if let url = URL(string: href) { return url }
        return href.addingPercentEncoding(withAllowedCharacters: .urlFragmentAllowed).flatMap(URL.init(string:))
    }
    private static func styleLinksWithoutUnderline(_ attr: NSMutableAttributedString) {
        let full = NSRange(location: 0, length: attr.length)
        attr.enumerateAttribute(.link, in: full) { val, r, _ in
            guard val != nil else { return }
            attr.removeAttribute(.underlineStyle, range: r)
            attr.addAttribute(.foregroundColor, value: linkColor, range: r)
            attr.addAttribute(.backgroundColor, value: fileTintBg, range: r)
        }
    }
    private static func matchRuleCodeSpan(_ rawCode: String) -> URL? {
        if let p = IdeStore.parseHiveTaskTarget(rawCode) { return URL(string: "hive://task/\(p.taskId)\(p.logId > 0 ? "?log=\(p.logId)" : "")") }
        let t = rawCode.trimmingCharacters(in: .whitespacesAndNewlines), ns = t as NSString
        guard let m = ruleCodeRe?.firstMatch(in: t, range: NSRange(location: 0, length: ns.length)), m.range(at: 1).location != NSNotFound,
              let rid = Int(ns.substring(with: m.range(at: 1))), rid > 0 else { return nil }
        return URL(string: "hive://rule/\(rid)")
    }
    private static func linkifyRules(in attr: NSMutableAttributedString) {
        guard attr.length > 0 else { return }
        let str = attr.string, ns = str as NSString, full = NSRange(location: 0, length: ns.length)
        if let tre = taskUrlRe {
            for m in tre.matches(in: str, range: full) where attr.attribute(.link, at: m.range.location, effectiveRange: nil) == nil {
                if let u = URL(string: ns.substring(with: m.range)) { attr.addAttribute(.link, value: u, range: m.range) }
            }
        }
        guard let re = ruleCiteRe else { return }
        for m in re.matches(in: str, range: full) {
            guard attr.attribute(.link, at: m.range.location, effectiveRange: nil) == nil, m.range(at: 1).location != NSNotFound,
                  let rid = Int(ns.substring(with: m.range(at: 1))), rid > 0, let url = URL(string: "hive://rule/\(rid)") else { continue }
            var tokStart = m.range.location
            while tokStart > 0 { let ch = ns.character(at: tokStart - 1); if ch == 32 || ch == 9 || ch == 10 || ch == 13 || ch == 40 || ch == 91 || ch == 60 || ch == 34 || ch == 39 { break }; tokStart -= 1 }
            let pre = ns.substring(with: NSRange(location: tokStart, length: m.range.location - tokStart)).lowercased()
            if pre.contains("://") || pre.contains("mailto:") || pre.contains("/") { continue }
            attr.addAttribute(.link, value: url, range: m.range)
        }
    }
    private static func appendTextWithMath(_ raw: String, to out: NSMutableAttributedString, baseFont: NSFont, color: NSColor, paraStyle: NSParagraphStyle?, baseAttrs: [NSAttributedString.Key: Any], baseDir: String? = nil, projectSlug: String? = nil, allowFileLinks: Bool = true) {
        let appendPlain: (String) -> Void = { chunk in
            guard !chunk.isEmpty else { return }
            if allowFileLinks {
                let linked = NSMutableAttributedString(attributedString: FileMentionLinker.linkifyProse(chunk, baseAttrs: baseAttrs, linkColor: linkColor, projectSlug: projectSlug, baseDir: baseDir))
                linkifyRules(in: linked); styleLinksWithoutUnderline(linked); out.append(linked)
            } else { out.append(NSAttributedString(string: chunk, attributes: baseAttrs)) }
        }
        guard raw.contains("$") || raw.contains("\\(") || raw.contains("\\[") else { appendPlain(raw); return }
        let ns = raw as NSString
        var cur = 0
        while cur < ns.length, let hit = LatexMathRenderer.nextMathSpan(in: ns, from: cur) {
            if hit.range.location > cur { appendPlain(ns.substring(with: NSRange(location: cur, length: hit.range.location - cur))) }
            out.append(LatexMathRenderer.render(hit.tex, baseFont: baseFont, color: color, paraStyle: paraStyle, display: hit.display))
            cur = hit.range.location + hit.range.length
        }
        if cur < ns.length { appendPlain(ns.substring(from: cur)) }
    }

    private static func inlineAttributed(_ raw: String, baseFont: NSFont = bodyFont, color: NSColor = fgColor, paraStyle: NSParagraphStyle? = nil, baseDir: String? = nil, projectSlug: String? = nil, allowFileLinks: Bool = true, depth: Int = 0) -> NSMutableAttributedString {
        let out = NSMutableAttributedString()
        var baseAttrs: [NSAttributedString.Key: Any] = [.font: baseFont, .foregroundColor: color]
        if let paraStyle { baseAttrs[.paragraphStyle] = paraStyle }
        guard depth < 4 else { return NSMutableAttributedString(string: raw, attributes: baseAttrs) }
        // Parse inline markdown recursively: [label](url), `code`, **bold**, *italic*, with math spans protected against *italic*
        let pattern = #"!?\[([^\]]+)\]\((?:<([^>\n]+)>|((?:[^()\s]|\([^()\s]*\))+))\)|`([^`]+)`|\*\*((?:(?!\*\*).)+)\*\*|\*([^*\n]+)\*"#
        guard let re = try? NSRegularExpression(pattern: pattern) else {
            appendTextWithMath(raw, to: out, baseFont: baseFont, color: color, paraStyle: paraStyle, baseAttrs: baseAttrs, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks)
            return out
        }
        let ns = raw as NSString
        var cursor = 0
        for m in re.matches(in: raw, range: NSRange(location: 0, length: ns.length)) {
            if m.range.location < cursor { continue }
            if m.range(at: 6).location != NSNotFound, let mh = LatexMathRenderer.nextMathSpan(in: ns, from: cursor), mh.range.location < m.range.location + m.range.length && mh.range.location + mh.range.length > m.range.location {
                if mh.range.location > cursor {
                    appendTextWithMath(ns.substring(with: NSRange(location: cursor, length: mh.range.location - cursor)), to: out, baseFont: baseFont, color: color, paraStyle: paraStyle, baseAttrs: baseAttrs, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks)
                }
                out.append(LatexMathRenderer.render(mh.tex, baseFont: baseFont, color: color, paraStyle: paraStyle, display: mh.display))
                cursor = mh.range.location + mh.range.length
                continue
            }
            if m.range.location > cursor {
                appendTextWithMath(ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor)), to: out, baseFont: baseFont, color: color, paraStyle: paraStyle, baseAttrs: baseAttrs, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks)
            }
            let hr = m.range(at: 2).location != NSNotFound ? m.range(at: 2) : m.range(at: 3)
            if m.range(at: 1).location != NSNotFound, hr.location != NSNotFound {
                let lbl = ns.substring(with: m.range(at: 1))
                let href = ns.substring(with: hr)
                if let url = resolveLinkDestination(href, baseDir: baseDir, projectSlug: projectSlug) {
                    let sub = inlineAttributed(lbl, baseFont: baseFont, color: linkColor, paraStyle: paraStyle, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: false, depth: depth + 1)
                    let fullR = NSRange(location: 0, length: sub.length)
                    sub.addAttribute(.foregroundColor, value: linkColor, range: fullR)
                    sub.addAttribute(.backgroundColor, value: fileTintBg, range: fullR)
                    sub.addAttribute(.link, value: url, range: fullR)
                    out.append(sub)
                } else {
                    out.append(NSAttributedString(string: ns.substring(with: m.range), attributes: baseAttrs))
                }
            } else if m.range(at: 4).location != NSNotFound {
                let codeStr = ns.substring(with: m.range(at: 4))
                var a = baseAttrs; a[.font] = monoFont; a[.backgroundColor] = codeBg
                if allowFileLinks, let url = FileMentionLinker.matchHiveRouteCodeSpan(codeStr) ?? FileMentionLinker.matchCodeSpan(codeStr).flatMap({ FileMentionLinker.fileURL(for: $0.path, line: $0.line, projectSlug: projectSlug, baseDir: baseDir) }) ?? matchRuleCodeSpan(codeStr) {
                    a[.foregroundColor] = linkColor; a[.backgroundColor] = fileTintBg; a[.link] = url
                }
                out.append(NSAttributedString(string: codeStr, attributes: a))
            } else if m.range(at: 5).location != NSNotFound {
                let boldF = NSFontManager.shared.convert(baseFont, toHaveTrait: .boldFontMask)
                out.append(inlineAttributed(ns.substring(with: m.range(at: 5)), baseFont: boldF, color: color, paraStyle: paraStyle, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks, depth: depth + 1))
            } else if m.range(at: 6).location != NSNotFound {
                let italF = NSFontManager.shared.convert(baseFont, toHaveTrait: .italicFontMask)
                out.append(inlineAttributed(ns.substring(with: m.range(at: 6)), baseFont: italF, color: color, paraStyle: paraStyle, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks, depth: depth + 1))
            }
            cursor = m.range.location + m.range.length
        }
        if cursor < ns.length {
            appendTextWithMath(ns.substring(from: cursor), to: out, baseFont: baseFont, color: color, paraStyle: paraStyle, baseAttrs: baseAttrs, baseDir: baseDir, projectSlug: projectSlug, allowFileLinks: allowFileLinks)
        }
        return out
    }

    private static func appendTable(headers: [String], rows: [[String]], to doc: NSMutableAttributedString, baseDir: String? = nil, projectSlug: String? = nil) {
        let cols = max(1, max(headers.count, rows.map(\.count).max() ?? 1))
        let table = NSTextTable(); table.numberOfColumns = cols; table.collapsesBorders = true; table.hidesEmptyCells = false
        table.setContentWidth(100, type: .percentageValueType)
        let allRows: [(isHeader: Bool, cells: [String])] = [(true, headers)] + rows.map { (false, $0) }
        for (rIdx, row) in allRows.enumerated() {
            for cIdx in 0..<cols {
                let block = NSTextTableBlock(table: table, startingRow: rIdx, rowSpan: 1, startingColumn: cIdx, columnSpan: 1)
                block.setWidth(1, type: .absoluteValueType, for: .border); block.setBorderColor(borderColor)
                for e: NSRectEdge in [.minX, .maxX] { block.setWidth(8, type: .absoluteValueType, for: .padding, edge: e) }
                for e: NSRectEdge in [.minY, .maxY] { block.setWidth(6, type: .absoluteValueType, for: .padding, edge: e) }
                block.backgroundColor = row.isHeader ? headBg : blockBg
                let ps = NSMutableParagraphStyle(); ps.textBlocks = [block]; ps.lineSpacing = 3
                let cellText = cIdx < row.cells.count ? row.cells[cIdx] : ""
                let f = row.isHeader ? boldFont : bodyFont
                let attr = inlineAttributed(cellText.isEmpty ? " " : cellText, baseFont: f, color: row.isHeader ? fgColor : mutedColor, paraStyle: ps, baseDir: baseDir, projectSlug: projectSlug)
                attr.append(NSAttributedString(string: "\n", attributes: [.font: f, .paragraphStyle: ps]))
                doc.append(attr)
            }
        }
    }

    static func build(_ markdown: String, baseDir: String? = nil, projectSlug: String? = nil) -> NSAttributedString {
        let doc = NSMutableAttributedString()
        let lines = markdown.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var i = 0, inCode = false, codeBuf: [String] = []
        let appendBreakIfNeeded = { if doc.length > 0 && !doc.string.hasSuffix("\n") { doc.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont])) } }
        while i < lines.count {
            let line = lines[i], trim = line.trimmingCharacters(in: .whitespaces)
            if trim.hasPrefix("```") {
                if inCode {
                    appendBreakIfNeeded()
                    let ps = NSMutableParagraphStyle(); ps.lineSpacing = 3; ps.paragraphSpacing = 10; ps.firstLineHeadIndent = 10; ps.headIndent = 10
                    let block = NSTextBlock(); block.backgroundColor = blockBg; block.setWidth(1, type: .absoluteValueType, for: .border); block.setBorderColor(borderColor); block.setWidth(10, type: .absoluteValueType, for: .padding)
                    ps.textBlocks = [block]
                    doc.append(NSAttributedString(string: codeBuf.joined(separator: "\n") + "\n", attributes: [.font: monoFont, .foregroundColor: mutedColor, .paragraphStyle: ps]))
                    codeBuf.removeAll(); inCode = false
                } else { inCode = true }
                i += 1; continue
            }
            if inCode { codeBuf.append(line); i += 1; continue }
            if trim.hasPrefix("$$") || trim.hasPrefix("\\[") {
                let isBr = trim.hasPrefix("\\["), closeTok = isBr ? "\\]" : "$$"
                var body = String(trim.dropFirst(2)), closed = false
                if let r = body.range(of: closeTok) { body = String(body[..<r.lowerBound]); closed = true }
                var j = i + 1, mLines = [body]
                while !closed && j < lines.count {
                    let lt = lines[j].trimmingCharacters(in: .whitespaces)
                    if let r = lt.range(of: closeTok) { mLines.append(String(lt[..<r.lowerBound])); closed = true; j += 1; break }
                    mLines.append(lines[j]); j += 1
                }
                if closed {
                    let expr = mLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                    if !expr.isEmpty {
                        appendBreakIfNeeded()
                        let ps = NSMutableParagraphStyle(); ps.alignment = .center; ps.lineSpacing = 4; ps.paragraphSpacing = 10
                        let block = NSTextBlock(); block.backgroundColor = blockBg; block.setWidth(1, type: .absoluteValueType, for: .border); block.setBorderColor(borderColor); block.setWidth(10, type: .absoluteValueType, for: .padding)
                        ps.textBlocks = [block]
                        let attr = NSMutableAttributedString(attributedString: LatexMathRenderer.render(expr, baseFont: bodyFont, color: fgColor, paraStyle: ps, display: true))
                        attr.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont, .paragraphStyle: ps]))
                        doc.append(attr); i = j; continue
                    }
                }
            }
            if i + 1 < lines.count && isTableRow(line) && isTableSep(lines[i + 1]) {
                appendBreakIfNeeded()
                let headers = splitCells(line); i += 2
                var tRows: [[String]] = []
                while i < lines.count && isTableRow(lines[i]) { tRows.append(splitCells(lines[i])); i += 1 }
                appendTable(headers: headers, rows: tRows, to: doc, baseDir: baseDir, projectSlug: projectSlug)
                continue
            }
            if trim.isEmpty || trim == "---" || trim == "***" { i += 1; continue }
            if trim.hasPrefix("### ") || trim.hasPrefix("## ") || trim.hasPrefix("# ") {
                appendBreakIfNeeded()
                let lvl = trim.prefix(while: { $0 == "#" }).count, txt = String(trim.dropFirst(lvl)).trimmingCharacters(in: .whitespaces)
                let size: CGFloat = lvl == 1 ? 19 : (lvl == 2 ? 15 : 13.5)
                let hf = NSFont(name: "Inter-SemiBold", size: size) ?? NSFont.systemFont(ofSize: size, weight: .semibold)
                let ps = NSMutableParagraphStyle(); ps.paragraphSpacingBefore = doc.length > 0 ? 16 : 0; ps.paragraphSpacing = 6
                let attr = inlineAttributed(txt, baseFont: hf, color: lvl == 3 ? linkColor : fgColor, paraStyle: ps, baseDir: baseDir, projectSlug: projectSlug)
                attr.append(NSAttributedString(string: "\n", attributes: [.font: hf, .paragraphStyle: ps]))
                doc.append(attr); i += 1; continue
            }
            appendBreakIfNeeded()
            let isBullet = trim.hasPrefix("- ") || trim.hasPrefix("* ") || trim.hasPrefix("• ")
            let ps = NSMutableParagraphStyle(); ps.lineSpacing = 4.5; ps.paragraphSpacing = isBullet ? 6 : 11
            if isBullet {
                let indent = CGFloat(line.prefix(while: { $0 == " " }).count) * 4
                ps.firstLineHeadIndent = 6 + indent; ps.headIndent = 18 + indent
                let attr = inlineAttributed("• " + String(trim.dropFirst(2)), baseFont: bodyFont, color: fgColor, paraStyle: ps, baseDir: baseDir, projectSlug: projectSlug)
                attr.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont, .paragraphStyle: ps]))
                doc.append(attr)
            } else {
                let attr = inlineAttributed(line, baseFont: bodyFont, color: fgColor, paraStyle: ps, baseDir: baseDir, projectSlug: projectSlug)
                attr.append(NSAttributedString(string: "\n", attributes: [.font: bodyFont, .paragraphStyle: ps]))
                doc.append(attr)
            }
            i += 1
        }
        if inCode && !codeBuf.isEmpty {
            let ps = NSMutableParagraphStyle(); ps.lineSpacing = 3
            doc.append(NSAttributedString(string: codeBuf.joined(separator: "\n"), attributes: [.font: monoFont, .foregroundColor: mutedColor, .paragraphStyle: ps]))
        }
        while doc.length > 0 && doc.string.hasSuffix("\n") { doc.deleteCharacters(in: NSRange(location: doc.length - 1, length: 1)) }
        return doc
    }
}

struct UnifiedMarkdownView: NSViewRepresentable {
    let markdown: String; var baseDir: String? = nil; var projectSlug: String? = nil
    let onQuote: (String) -> Void; var onOpenLink: ((String) -> Void)? = nil
    func makeCoordinator() -> Coordinator { Coordinator(onOpenLink: onOpenLink) }
    func makeNSView(context: Context) -> ReplyTextView {
        let view = ReplyTextView(frame: .zero)
        view.isEditable = false; view.isSelectable = true; view.isAutomaticLinkDetectionEnabled = false; view.drawsBackground = false
        view.textContainerInset = .zero; view.textContainer?.lineFragmentPadding = 0; view.textContainer?.widthTracksTextView = true; view.textContainer?.heightTracksTextView = false
        view.isVerticallyResizable = false; view.isHorizontallyResizable = false
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentHuggingPriority(.defaultLow, for: .horizontal)
        view.linkTextAttributes = [.foregroundColor: NSColor(Ink.link), .cursor: NSCursor.pointingHand]
        view.delegate = context.coordinator
        apply(view)
        return view
    }
    func updateNSView(_ view: ReplyTextView, context: Context) {
        view.onQuote = onQuote; view.wraps = true; context.coordinator.onOpenLink = onOpenLink
        if view.sourceText != markdown { apply(view) }
    }
    private func apply(_ view: ReplyTextView) {
        view.sourceText = markdown; view.isCode = false; view.wraps = true
        view.textStorage?.setAttributedString(UnifiedMarkdownBuilder.build(markdown, baseDir: baseDir, projectSlug: projectSlug))
    }
    func sizeThatFits(_ proposal: ProposedViewSize, nsView: ReplyTextView, context: Context) -> CGSize? {
        guard let lm = nsView.layoutManager, let tc = nsView.textContainer else { return nil }
        if let pw = proposal.width, pw <= 1 { return CGSize(width: max(0, pw), height: 20) }
        let fallback: CGFloat = nsView.bounds.width > 1 ? nsView.bounds.width : 640
        let targetWidth: CGFloat = (proposal.width?.isFinite == true) ? max(80, proposal.width!) : fallback
        tc.containerSize = NSSize(width: targetWidth, height: .greatestFiniteMagnitude)
        lm.ensureLayout(for: tc)
        let used = lm.usedRect(for: tc)
        if nsView.bounds.width > 1 && abs(targetWidth - nsView.bounds.width) > 0.5 {
            tc.containerSize = NSSize(width: nsView.bounds.width, height: .greatestFiniteMagnitude)
            lm.ensureLayout(for: tc)
        }
        return CGSize(width: targetWidth, height: max(20, ceil(used.height) + 4))
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var onOpenLink: ((String) -> Void)?
        init(onOpenLink: ((String) -> Void)?) { self.onOpenLink = onOpenLink }
        func textViewDidChangeSelection(_ notification: Notification) {
            guard let view = notification.object as? ReplyTextView else { return }
            let snippet = view.selectedSnippet
            if snippet.isEmpty {
                QuoteFloatingPanel.shared.hide(ifOwner: view)
                if ReplyTextView.active === view { ReplyTextView.active = nil }
            } else {
                if ReplyTextView.active !== view { ReplyTextView.active?.clearSelection() }
                ReplyTextView.active = view
                QuoteFloatingPanel.shared.show(for: view, snippet: snippet)
            }
        }
        func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
            let target = (link as? URL)?.absoluteString ?? (link as? String) ?? ""
            guard !target.isEmpty else { return false }
            if let onOpenLink { onOpenLink(target); return true }
            if let url = URL(string: target), ["http", "https"].contains(url.scheme ?? "") {
                NSWorkspace.shared.open(url); return true
            }
            return false
        }
    }
}

struct OutcomeImageItem: Equatable, Identifiable { let caption, source: String; var id: String { "\(source)|\(caption)" } }

struct OutcomeImageSource: Equatable {
    let apiPath: String?; let localURL, remoteURL: URL?; let displayName: String
    private static let queryValueAllowed: CharacterSet = {
        var c = CharacterSet.alphanumerics
        c.insert(charactersIn: "-_.~")
        return c
    }()
    static func filePreviewAPIPath(for localPath: String) -> String {
        let enc = localPath.addingPercentEncoding(withAllowedCharacters: queryValueAllowed) ?? localPath
        return "/api/file-preview?path=\(enc)&raw=1"
    }
    private static func previewTargetPath(from api: String) -> String? {
        guard let comps = URLComponents(string: "http://localhost\(api)"),
              let raw = comps.queryItems?.first(where: { $0.name == "path" })?.value else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
    private static func ensureRawPreviewQuery(_ api: String) -> String {
        let low = api.lowercased()
        if low.contains("&raw=1") || low.contains("?raw=1") { return api }
        return api.contains("?") ? "\(api)&raw=1" : "\(api)?raw=1"
    }
    static func resolve(_ raw: String) -> OutcomeImageSource {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines), p = (t.hasPrefix("<") && t.hasSuffix(">")) ? String(t.dropFirst().dropLast()).trimmingCharacters(in: .whitespacesAndNewlines) : t
        let low = p.lowercased(), nm: (String) -> String = { let n = ($0 as NSString).lastPathComponent; return n.isEmpty ? "Image" : n }
        if low.hasPrefix("http://") || low.hasPrefix("https://") {
            if let r = p.range(of: "/api/file-preview?") {
                let api = ensureRawPreviewQuery(String(p[r.lowerBound...]))
                let target = previewTargetPath(from: api)
                let loc = target.flatMap { ($0.hasPrefix("/") && !$0.hasPrefix("/api/")) ? URL(fileURLWithPath: $0) : nil }
                return .init(apiPath: api, localURL: loc, remoteURL: URL(string: p), displayName: nm(target ?? api))
            }
            if let r = p.range(of: "/api/files/") { let api = String(p[r.lowerBound...]); return .init(apiPath: api, localURL: nil, remoteURL: URL(string: p), displayName: nm(api)) }
            let u = URL(string: p); return .init(apiPath: nil, localURL: nil, remoteURL: u, displayName: nm(u?.lastPathComponent ?? ""))
        }
        if low.hasPrefix("/api/file-preview?") || low.hasPrefix("api/file-preview?") {
            let api = ensureRawPreviewQuery(p.hasPrefix("/") ? p : "/\(p)")
            let target = previewTargetPath(from: api)
            let loc = target.flatMap { ($0.hasPrefix("/") && !$0.hasPrefix("/api/")) ? URL(fileURLWithPath: $0) : nil }
            return .init(apiPath: api, localURL: loc, remoteURL: nil, displayName: nm(target ?? api))
        }
        if low.hasPrefix("/api/files/") || low.hasPrefix("api/files/") {
            let api = p.hasPrefix("/") ? p : "/\(p)", rest = String(api.dropFirst("/api/files".count))
            let loc = ["/Users/", "/home/", "/var/", "/tmp/", "/private/"].contains(where: { rest.hasPrefix($0) }) ? URL(fileURLWithPath: rest.removingPercentEncoding ?? rest) : nil
            return .init(apiPath: api, localURL: loc, remoteURL: nil, displayName: nm(loc?.path ?? api))
        }
        if let loc = IdeStore.localFileURL(for: p) {
            return .init(apiPath: filePreviewAPIPath(for: loc.path), localURL: loc, remoteURL: nil, displayName: nm(loc.path))
        }
        return .init(apiPath: nil, localURL: nil, remoteURL: nil, displayName: "Image")
    }
}

enum RichOutcomeBlock: Equatable { case document(String), diff(String), image(String, String), imageGallery([OutcomeImageItem]), collapsible(String, String) }

enum RichOutcomeParser {
    private static let rasterExts: Set<String> = ["png", "jpg", "jpeg", "webp", "gif"]
    static func decodeHtmlEntities(_ raw: String) -> String {
        guard raw.contains("&") else { return raw }
        return raw.replacingOccurrences(of: "&nbsp;", with: " ").replacingOccurrences(of: "&quot;", with: "\"").replacingOccurrences(of: "&#39;", with: "'").replacingOccurrences(of: "&apos;", with: "'").replacingOccurrences(of: "&#x27;", with: "'", options: .caseInsensitive).replacingOccurrences(of: "&lt;", with: "<").replacingOccurrences(of: "&gt;", with: ">").replacingOccurrences(of: "&amp;", with: "&")
    }
    static func isImageFilename(_ s: String) -> Bool { rasterExts.contains(((String((s.split(separator: "?", maxSplits: 1).first ?? s[...]).split(separator: "#", maxSplits: 1).first ?? "")) as NSString).pathExtension.lowercased()) }
    static func isImageLink(isBang: Bool, label: String, href: String) -> Bool {
        let h = href.trimmingCharacters(in: .whitespacesAndNewlines), low = h.lowercased()
        guard !h.isEmpty else { return false }
        if isBang { return true }
        if low.hasPrefix("/api/file-preview?") || low.hasPrefix("api/file-preview?") || ((low.hasPrefix("http://") || low.hasPrefix("https://")) && low.contains("/api/file-preview?")) {
            return isImageFilename(OutcomeImageSource.resolve(h).displayName) || isImageFilename(label)
        }
        if low.hasPrefix("/api/files/") || low.hasPrefix("api/files/") || ((low.hasPrefix("http://") || low.hasPrefix("https://")) && low.contains("/api/files/")) { return isImageFilename(h) || isImageFilename(label) }
        if let loc = IdeStore.localFileURL(for: h) { return isImageFilename(loc.path) || isImageFilename(label) }
        return (low.hasPrefix("http://") || low.hasPrefix("https://")) && isImageFilename(h)
    }
    static func extractImageLinks(from markdown: String) -> [OutcomeImageItem] {
        guard let re = try? NSRegularExpression(pattern: #"(!?)\[([^\]]*)\]\((?:<([^>\n]+)>|((?:[^()\s]|\([^()\s]*\))+))\)"#) else { return [] }
        var out: [OutcomeImageItem] = [], seen: Set<String> = [], inCode = false
        for line in markdown.components(separatedBy: "\n") {
            if line.trimmingCharacters(in: .whitespaces).hasPrefix("```") { inCode.toggle(); continue }
            if inCode { continue }
            let ns = line as NSString
            for m in re.matches(in: line, range: NSRange(location: 0, length: ns.length)) where ns.substring(to: m.range.location).filter({ $0 == "`" }).count % 2 == 0 {
                let hr = m.range(at: 3).location != NSNotFound ? m.range(at: 3) : m.range(at: 4)
                guard hr.location != NSNotFound else { continue }
                let href = ns.substring(with: hr).trimmingCharacters(in: .whitespacesAndNewlines)
                let clean = ns.substring(with: m.range(at: 2)).replacingOccurrences(of: #"[`*_]+"#, with: "", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
                guard isImageLink(isBang: m.range(at: 1).length > 0, label: clean, href: href), seen.insert(href).inserted else { continue }
                out.append(OutcomeImageItem(caption: clean.isEmpty ? OutcomeImageSource.resolve(href).displayName : clean, source: href))
            }
        }
        return out
    }
    /// Coalesce all contiguous headings, paragraphs, bullets, links, code, and tables into one continuous
    /// `.document` block so drag-selection for Quote spans across every paragraph and table cell uninterrupted.
    static func parse(_ raw: String) -> [RichOutcomeBlock] {
        var blocks: [RichOutcomeBlock] = []
        var docLines: [String] = []
        var codeLines: [String] = []
        var codeLang = ""
        var inCode = false
        let flushDoc = {
            let txt = docLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !txt.isEmpty {
                blocks.append(.document(txt))
                let gallery = extractImageLinks(from: txt)
                if !gallery.isEmpty { blocks.append(.imageGallery(gallery)) }
            }
            docLines.removeAll()
        }
        let imgRe = try? NSRegularExpression(pattern: #"^(?:[-*•]\s+|\d+\.\s+)?!\[([^\]]*)\]\((?:<([^>\n]+)>|((?:[^()\s]|\([^()\s]*\))+))\)$"#)
        let htmlImgRe = try? NSRegularExpression(pattern: #"<img\b[^>]*\bsrc\s*=\s*["']([^"']+)["'][^>]*>"#, options: [.caseInsensitive])
        let htmlAltRe = try? NSRegularExpression(pattern: #"\balt\s*=\s*["']([^"']*)["']"#, options: [.caseInsensitive])
        let stripped = raw.replacingOccurrences(of: #"\s*\[M\d+\]"#, with: "", options: .regularExpression)
        let allLines = stripped.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var idx = 0
        while idx < allLines.count {
            let line = allLines[idx]; idx += 1
            let trim = line.trimmingCharacters(in: .whitespaces)
            if trim.hasPrefix("```") {
                if inCode {
                    let body = codeLines.joined(separator: "\n")
                    if codeLang == "diff" || looksLikeUnifiedDiff(body) {
                        flushDoc()
                        blocks.append(.diff(body))
                    } else {
                        docLines.append("```" + codeLang)
                        docLines.append(contentsOf: codeLines)
                        docLines.append("```")
                    }
                    codeLines.removeAll(); codeLang = ""; inCode = false
                } else {
                    codeLang = String(trim.dropFirst(3)).trimmingCharacters(in: .whitespaces).lowercased()
                    inCode = true
                }
                continue
            }
            if inCode { codeLines.append(line); continue }
            if let openRange = trim.range(of: #"^<details\b[^>]*>"#, options: [.regularExpression, .caseInsensitive]) {
                flushDoc()
                var innerLines = [String(trim[openRange.upperBound...])]
                var depth = 1
                if let closeR = innerLines[0].range(of: #"</details>"#, options: .caseInsensitive) {
                    innerLines[0] = String(innerLines[0][..<closeR.lowerBound]); depth = 0
                }
                while depth > 0 && idx < allLines.count {
                    let cur = allLines[idx]; idx += 1
                    if cur.range(of: #"<details\b"#, options: .caseInsensitive) != nil { depth += 1 }
                    if let closeR = cur.range(of: #"</details>"#, options: .caseInsensitive) {
                        depth -= 1
                        if depth == 0 {
                            let before = String(cur[..<closeR.lowerBound])
                            if !before.trimmingCharacters(in: .whitespaces).isEmpty { innerLines.append(before) }
                            break
                        }
                    }
                    innerLines.append(cur)
                }
                var body = innerLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                var summary = "Details"
                if let sumRe = try? NSRegularExpression(pattern: #"<summary\b[^>]*>([\s\S]*?)</summary>"#, options: .caseInsensitive),
                   let m = sumRe.firstMatch(in: body, range: NSRange(body.startIndex..., in: body)),
                   let fullR = Range(m.range, in: body), let textR = Range(m.range(at: 1), in: body) {
                    let s = decodeHtmlEntities(String(body[textR]).replacingOccurrences(of: #"<[^>]+>"#, with: "", options: .regularExpression)).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !s.isEmpty { summary = s }
                    body.removeSubrange(fullR)
                    body = body.trimmingCharacters(in: .whitespacesAndNewlines)
                }
                if !body.isEmpty { blocks.append(.collapsible(summary, body)) }
                continue
            }
            if let imgRe, let m = imgRe.firstMatch(in: trim, range: NSRange(trim.startIndex..., in: trim)),
               let r1 = Range(m.range(at: 1), in: trim),
               let r2 = Range(m.range(at: 2).location != NSNotFound ? m.range(at: 2) : m.range(at: 3), in: trim) {
                flushDoc()
                blocks.append(.image(String(trim[r1]), String(trim[r2])))
                continue
            }
            if let htmlImgRe, let m = htmlImgRe.firstMatch(in: trim, range: NSRange(trim.startIndex..., in: trim)),
               let srcR = Range(m.range(at: 1), in: trim) {
                let src = String(trim[srcR]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !src.isEmpty {
                    var alt = ""
                    if let htmlAltRe, let am = htmlAltRe.firstMatch(in: trim, range: NSRange(trim.startIndex..., in: trim)),
                       let altR = Range(am.range(at: 1), in: trim) {
                        alt = String(trim[altR]).trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                    flushDoc()
                    blocks.append(.image(alt, src))
                    continue
                }
            }
            docLines.append(line)
        }
        if inCode && !codeLines.isEmpty {
            let body = codeLines.joined(separator: "\n")
            if codeLang == "diff" || looksLikeUnifiedDiff(body) {
                flushDoc()
                blocks.append(.diff(body))
            } else {
                docLines.append("```" + codeLang)
                docLines.append(contentsOf: codeLines)
                docLines.append("```")
            }
        }
        flushDoc()
        return blocks
    }

    static func collectImages(from blocks: [RichOutcomeBlock]) -> [OutcomeImageItem] {
        var out: [OutcomeImageItem] = [], seen: Set<String> = []
        func push(_ caption: String, _ src: String) {
            let s = src.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !s.isEmpty, seen.insert(s).inserted else { return }
            out.append(OutcomeImageItem(caption: caption.isEmpty ? OutcomeImageSource.resolve(s).displayName : caption, source: s))
        }
        func walk(_ bs: [RichOutcomeBlock]) {
            for b in bs {
                switch b {
                case let .image(c, s): push(c, s)
                case let .imageGallery(items): for it in items { push(it.caption, it.source) }
                case let .collapsible(_, md): walk(parse(md))
                default: break
                }
            }
        }
        walk(blocks)
        return out
    }

    static func looksLikeUnifiedDiff(_ text: String) -> Bool {
        let lines = text.components(separatedBy: "\n")
        return lines.contains(where: { $0.hasPrefix("@@ ") })
            && (lines.contains(where: { $0.hasPrefix("+++ ") || $0.hasPrefix("diff --git ") }))
    }
}

struct DiffFileSection: Identifiable, Equatable {
    let id: Int; let path: String; let added: Int; let removed: Int; let lines: [String]; var rawSlice: String = ""
}

enum DiffParser {
    private static let plumbing = ["diff --git ", "index ", "--- ", "+++ ", "old mode ", "new mode ", "new file mode ", "deleted file mode ", "similarity index ", "dissimilarity index ", "rename from ", "rename to ", "copy from ", "copy to "]
    static func isPlumbingHeader(_ line: String) -> Bool { plumbing.contains(where: { line.hasPrefix($0) }) }
    static func split(_ raw: String) -> [DiffFileSection] {
        var files: [DiffFileSection] = [], curPath = "Changes", curFallback = "", curLines: [String] = []
        let flush = {
            guard !curLines.isEmpty else { return }
            var adds = 0, dels = 0, seenHunk = false, display: [String] = []
            for l in curLines {
                if l.hasPrefix("@@ ") || l == "@@" { if seenHunk { display.append("⋯") }; seenHunk = true; continue }
                if !seenHunk && isPlumbingHeader(l) { continue }
                if l.hasPrefix("+") && (seenHunk || !l.hasPrefix("+++")) { adds += 1 }
                else if l.hasPrefix("-") && (seenHunk || !l.hasPrefix("---")) { dels += 1 }
                display.append(l)
            }
            files.append(DiffFileSection(id: files.count, path: (curPath == "Changes" && !curFallback.isEmpty) ? curFallback : curPath, added: adds, removed: dels, lines: display, rawSlice: curLines.joined(separator: "\n")))
            curLines = []; curFallback = ""
        }
        var norm = raw.replacingOccurrences(of: "\r\n", with: "\n"); if norm.hasSuffix("\n") { norm.removeLast() }
        for line in norm.components(separatedBy: "\n") {
            if line.hasPrefix("diff --git ") {
                flush()
                let parts = line.components(separatedBy: " b/")
                curPath = parts.count > 1 ? parts[1] : String(line.dropFirst("diff --git ".count))
            } else if curPath == "Changes" {
                if line.hasPrefix("+++ b/") { curPath = String(line.dropFirst("+++ b/".count)) }
                else if line.hasPrefix("+++ ") && line != "+++ /dev/null" { curPath = String(line.dropFirst(4)) }
                else if line.hasPrefix("--- a/") { curFallback = String(line.dropFirst("--- a/".count)) }
            }
            curLines.append(line)
        }
        flush()
        return files
    }
}

struct DiffOutcomeView: View {
    let diff: String; var onOpenFile: ((String) -> Void)? = nil; var onOpenFileDiff: ((String, String) -> Void)? = nil; var hideSingleFileHeader: Bool = false
    var onQuote: ((String) -> Void)? = nil; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var selectMode: Bool = false
    static let defaultChangesExpanded = false
    @State private var showChanges = DiffOutcomeView.defaultChangesExpanded; @State private var hoveredId: Int? = nil

    static func summaryStats(for sections: [DiffFileSection]) -> (files: Int, added: Int, removed: Int, totalLines: Int) {
        let adds = sections.reduce(0) { $0 + $1.added }, dels = sections.reduce(0) { $0 + $1.removed }
        return (sections.count, adds, dels, sections.reduce(0) { $0 + $1.lines.count })
    }
    static func defaultCollapsedIds(for sections: [DiffFileSection]) -> Set<Int> { Set(sections.map(\.id)) }
    private func commentDiff(_ sec: DiffFileSection) {
        let excerpt = sec.lines.prefix(6).joined(separator: "\n")
        if let onPickElement {
            onPickElement(WorkspaceElementRef(label: "Diff: \(sec.path)", selector: "diff:\(sec.path)", tag: "diff", text: excerpt, frameHref: "", cropPath: ""))
        } else { onQuote?(excerpt) }
    }
    private func openFile(_ sec: DiffFileSection) {
        guard sec.path != "Changes" else { return }
        if let onOpenFileDiff { onOpenFileDiff(sec.path, sec.rawSlice) }
        else if let onOpenFile { onOpenFile(sec.path) }
        else { _ = IdeStore.shared.openFileTab(path: sec.path, inlineDiff: sec.rawSlice.isEmpty ? nil : sec.rawSlice, preferDiff: true) }
    }
    var body: some View {
        let sections = DiffParser.split(diff), suppressHeader = hideSingleFileHeader && sections.count <= 1
        let stats = Self.summaryStats(for: sections)
        VStack(alignment: .leading, spacing: 8) {
            if !suppressHeader && !sections.isEmpty {
                Button { showChanges.toggle() } label: {
                    HStack(spacing: 6) {
                        Text("Changes").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.muted)
                        Text("\(stats.files) \(stats.files == 1 ? "file" : "files")").font(Ink.metaFont).foregroundStyle(Ink.faint)
                        Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(showChanges ? 180 : 0))
                        Spacer()
                        if stats.added > 0 { Text("+\(stats.added)").font(mono(11.5)).foregroundStyle(Ink.good) }
                        if stats.removed > 0 { Text("-\(stats.removed)").font(mono(11.5)).foregroundStyle(Ink.alert) }
                    }.padding(.horizontal, 2).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor()
            }
            if suppressHeader || showChanges {
                FlatHairlineList {
                    ForEach(Array(sections.enumerated()), id: \.element.id) { idx, sec in
                        if idx > 0 { Hair() }
                        HStack(spacing: 8) {
                            Button { if selectMode { commentDiff(sec) } else { openFile(sec) } } label: {
                                HStack(spacing: 8) {
                                    FileTypeIcon(path: sec.path, size: 13)
                                    Text(sec.path).font(mono(12)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                                    Spacer(minLength: 4)
                                    if sec.added > 0 { Text("+\(sec.added)").font(mono(11.5)).foregroundStyle(Ink.good).fixedSize() }
                                    if sec.removed > 0 { Text("-\(sec.removed)").font(mono(11.5)).foregroundStyle(Ink.alert).fixedSize() }
                                }.contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor().help("Open \(sec.path) in right panel")
                            if selectMode, (onPickElement != nil || onQuote != nil) {
                                Button("Quote") { commentDiff(sec) }.buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey).handCursor().help("Quote \(sec.path) diff")
                            }
                        }
                        .padding(.horizontal, 10).padding(.vertical, 8)
                        .background(hoveredId == sec.id ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                        .onHover { hoveredId = $0 ? sec.id : (hoveredId == sec.id ? nil : hoveredId) }
                        .contextMenu {
                            if sec.path != "Changes" { Button("Open \(sec.path)") { openFile(sec) } }
                            if onPickElement != nil || onQuote != nil { Button("Quote diff") { commentDiff(sec) } }
                        }
                    }
                }
            }
        }
    }
}

private struct CollapsibleOutcomeSection: View {
    let summary: String; let bodyMarkdown: String; var baseDir: String? = nil; var projectSlug: String? = nil; var gallery: [OutcomeImageItem] = []
    let onQuote: (String) -> Void; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var selectMode: Bool = false; let onOpenLink: (String) -> Void; var onOpenFileDiff: ((String, String) -> Void)? = nil
    @State private var open = false
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { open.toggle() } label: {
                HStack(spacing: 6) {
                    Text(summary).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Spacer()
                    Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(open ? 180 : 0))
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if open {
                Hair()
                RichOutcomeView(markdown: bodyMarkdown, baseDir: baseDir, projectSlug: projectSlug, sharedGallery: gallery, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode, onOpenLink: onOpenLink, onOpenFileDiff: onOpenFileDiff)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
        .background(Ink.card.opacity(0.72), in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
    }
}

private struct OutcomeImageCard: View {
    private static let cache: NSCache<NSString, NSImage> = { let c = NSCache<NSString, NSImage>(); c.totalCostLimit = 64 * 1024 * 1024; return c }()
    let caption, source: String; var compact = false; var gallery: [OutcomeImageItem] = []; var onQuote: ((String) -> Void)? = nil; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var selectMode: Bool = false; let onOpenLink: (String) -> Void
    @State private var picture: NSImage?; @State private var loadDone = false; @State private var reloadToken = 0; @State private var hovering = false
    init(caption: String, source: String, compact: Bool = false, gallery: [OutcomeImageItem] = [], onQuote: ((String) -> Void)? = nil, onPickElement: ((WorkspaceElementRef) -> Void)? = nil, selectMode: Bool = false, onOpenLink: @escaping (String) -> Void) {
        self.caption = caption; self.source = source; self.compact = compact; self.gallery = gallery; self.onQuote = onQuote; self.onPickElement = onPickElement; self.selectMode = selectMode; self.onOpenLink = onOpenLink
        let cached = Self.cache.object(forKey: source as NSString); _picture = State(initialValue: cached); _loadDone = State(initialValue: cached != nil)
    }
    private func commentImage(title: String, src: String, localURL: URL?) {
        let ref = WorkspaceElementRef(label: title, selector: "img", tag: "img", text: title, frameHref: src, cropPath: localURL?.path ?? "")
        if let onPickElement { onPickElement(ref) } else { onQuote?(ref.markdownQuote) }
    }
    private func openLightbox(picture: NSImage, title: String, localURL: URL?) {
        let items = gallery.map { LightboxItem(source: $0.source, title: $0.caption, image: Self.cache.object(forKey: $0.source as NSString), localURL: OutcomeImageSource.resolve($0.source).localURL) }
        let idx = items.firstIndex(where: { $0.source == source }) ?? 0
        ImageLightboxPanel.shared.show(image: picture, title: title, localURL: localURL, items: items, startIndex: idx, onComment: (onPickElement != nil || onQuote != nil) ? { it in
            commentImage(title: it.title.isEmpty ? OutcomeImageSource.resolve(it.source).displayName : it.title, src: it.source, localURL: it.localURL)
        } : nil)
    }
    private func store(_ img: NSImage) { Self.cache.setObject(img, forKey: source as NSString, cost: max(1, Int(img.size.width * img.size.height * 4))); picture = img; loadDone = true }
    private func fetchAPI(_ api: String) async -> Data? {
        let parts = api.split(separator: "?", maxSplits: 1)
        let rawPath = String(parts[0])
        let encPath = rawPath.contains("%") ? rawPath : (rawPath.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? rawPath)
        let encApi = parts.count > 1 ? "\(encPath)?\(parts[1])" : encPath
        if let d = await IdeStore.shared.apiData("GET", encApi, silent: true) { return d }
        if let n = IdeStore.shared.node, let u = IdeStore.serverFileURL(for: api, base: n.base, token: n.token), let (d, r) = try? await URLSession.shared.data(from: u), (r as? HTTPURLResponse)?.statusCode == 200 { return d }
        return nil
    }
    private func loadBytes(_ src: OutcomeImageSource) async -> Data? {
        if let loc = src.localURL {
            if let d = await Task.detached(priority: .userInitiated, operation: { try? Data(contentsOf: loc) }).value { return d }
            if loc.deletingLastPathComponent().lastPathComponent == "files" {
                let nm = loc.lastPathComponent, api = nm.split(separator: "-", maxSplits: 1).first.flatMap { Int($0) }.map { "/api/files/\($0)" } ?? "/api/files/\(nm)"
                if let d = await fetchAPI(api) { return d }
            }
            let previewApi = src.apiPath ?? OutcomeImageSource.filePreviewAPIPath(for: loc.path)
            if let d = await fetchAPI(previewApi) { return d }
        }
        if let api = src.apiPath, src.localURL == nil, let d = await fetchAPI(api) { return d }
        if let r = src.remoteURL, src.apiPath == nil, let (d, resp) = try? await URLSession.shared.data(from: r), (resp as? HTTPURLResponse)?.statusCode == 200 { return d }
        return nil
    }
    var body: some View {
        let resolved = OutcomeImageSource.resolve(source), title = caption.isEmpty ? resolved.displayName : caption
        let existingLocal = resolved.localURL.flatMap { FileManager.default.fileExists(atPath: $0.path) ? $0 : nil }
        Group {
            if let picture {
                let aspect = picture.size.width / max(1, picture.size.height)
                let fitW: CGFloat? = compact ? nil : min(520, max(140, ceil(min(340 * aspect, picture.size.width))))
                let capMaxW: CGFloat? = compact ? nil : max(fitW ?? 240, 240)
                VStack(alignment: .leading, spacing: 6) {
                    ZStack(alignment: .topTrailing) {
                        Button {
                            if selectMode || NSEvent.modifierFlags.contains(.option) { commentImage(title: title, src: source, localURL: existingLocal) }
                            else { openLightbox(picture: picture, title: title, localURL: existingLocal) }
                        } label: {
                            Image(nsImage: picture).resizable().scaledToFit()
                                .frame(maxWidth: compact ? .infinity : fitW, minHeight: compact ? 110 : nil, maxHeight: compact ? 165 : 340)
                                .background(compact ? Ink.bg : Color.clear, in: RoundedRectangle(cornerRadius: 10))
                                .clipShape(RoundedRectangle(cornerRadius: 10))
                                .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(selectMode && hovering ? Ink.honey : Ink.line.opacity(0.45)))
                                .contentShape(RoundedRectangle(cornerRadius: 10))
                        }.buttonStyle(HandPlain()).handCursor().help(selectMode ? "Click to quote image" : "Click to view full size (⌥Click to quote)")
                        if selectMode, (onPickElement != nil || onQuote != nil) {
                            Button("Quote") { commentImage(title: title, src: source, localURL: existingLocal) }
                                .buttonStyle(HandPlain()).handCursor()
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.text)
                                .padding(.horizontal, 9).frame(height: 24)
                                .background(Ink.card.opacity(0.94), in: Capsule())
                                .padding(8).zIndex(2)
                                .help("Quote this image")
                        }
                    }
                    if compact || !caption.isEmpty {
                        HStack(spacing: 6) {
                            Text(title).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.middle)
                            if compact { Spacer(minLength: 4) }
                            Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                        }
                        .frame(maxWidth: capMaxW, alignment: .leading)
                        .padding(.horizontal, 2)
                    }
                }.onHover { hovering = $0 }.contextMenu {
                    if onPickElement != nil || onQuote != nil { Button("Quote image") { commentImage(title: title, src: source, localURL: existingLocal) } }
                    Button("View Full Size") { openLightbox(picture: picture, title: title, localURL: existingLocal) }
                    Button("Open in Default App") {
                        if let loc = existingLocal { NSWorkspace.shared.open(loc) }
                        else if let api = resolved.apiPath ?? resolved.localURL.map({ OutcomeImageSource.filePreviewAPIPath(for: $0.path) }),
                                let n = IdeStore.shared.node, let u = IdeStore.serverFileURL(for: api, base: n.base, token: n.token) { NSWorkspace.shared.open(u) }
                        else if let rem = resolved.remoteURL { NSWorkspace.shared.open(rem) }
                        else { onOpenLink(source) }
                    }
                }
            } else if !loadDone {
                HStack(spacing: 7) {
                    Spinner()
                    Text(title).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 4)
                }.padding(.horizontal, 10).padding(.vertical, 8).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            } else {
                HStack(spacing: 8) {
                    Image(systemName: "photo.badge.exclamationmark").font(.system(size: 12.5)).foregroundStyle(Ink.faint)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(title).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                        Text("Image unavailable on server").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    }
                    Spacer(minLength: 6)
                    Button("Retry") { reloadToken += 1 }.buttonStyle(HandPlain()).font(Ink.metaFont(.medium)).foregroundStyle(Ink.link).handCursor()
                }.padding(.horizontal, 10).padding(.vertical, 8).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
        }
        .task(id: "\(source)#\(reloadToken)") {
            if reloadToken == 0, let cached = Self.cache.object(forKey: source as NSString) { picture = cached; loadDone = true; return }
            picture = nil; loadDone = false
            if let d = await loadBytes(OutcomeImageSource.resolve(source)), let img = NSImage(data: d), !Task.isCancelled { store(img) } else if !Task.isCancelled { loadDone = true }
        }
    }
}

struct RichOutcomeView: View {
    let markdown: String; var baseDir: String? = nil; var projectSlug: String? = nil; var sharedGallery: [OutcomeImageItem]? = nil
    let onQuote: (String) -> Void; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var selectMode: Bool = false
    let onOpenLink: (String) -> Void; var onOpenFileDiff: ((String, String) -> Void)? = nil
    private let galleryCols = [GridItem(.adaptive(minimum: 200, maximum: 280), spacing: 10, alignment: .top)]
    var body: some View {
        let blocks = RichOutcomeParser.parse(markdown)
        let allImages = sharedGallery ?? RichOutcomeParser.collectImages(from: blocks)
        VStack(alignment: .leading, spacing: 20) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                switch block {
                case let .document(doc):
                    UnifiedMarkdownView(markdown: doc, baseDir: baseDir, projectSlug: projectSlug, onQuote: onQuote, onOpenLink: onOpenLink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                case let .diff(patch):
                    DiffOutcomeView(diff: patch, onOpenFileDiff: onOpenFileDiff, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode)
                case let .image(caption, path):
                    OutcomeImageCard(caption: caption, source: path, compact: false, gallery: allImages, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode, onOpenLink: onOpenLink)
                case let .imageGallery(items):
                    if items.count == 1, let only = items.first {
                        OutcomeImageCard(caption: only.caption, source: only.source, compact: false, gallery: allImages, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode, onOpenLink: onOpenLink)
                    } else {
                        LazyVGrid(columns: galleryCols, alignment: .leading, spacing: 10) {
                            ForEach(items) { item in OutcomeImageCard(caption: item.caption, source: item.source, compact: true, gallery: allImages, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode, onOpenLink: onOpenLink) }
                        }
                    }
                case let .collapsible(summary, body):
                    CollapsibleOutcomeSection(summary: summary, bodyMarkdown: body, baseDir: baseDir, projectSlug: projectSlug, gallery: allImages, onQuote: onQuote, onPickElement: onPickElement, selectMode: selectMode, onOpenLink: onOpenLink, onOpenFileDiff: onOpenFileDiff)
                }
            }
        }
    }
}

struct TaskSettingControl: Identifiable, Equatable {
    let key, title, detail, consequence, section, kind, currentText, targetValue, undoValue: String; let active: Bool
    let buttonLabel, extraJson: String
    var id: String { "\(key):\(targetValue)" }
}

private struct InlineNeedsErrorCard: View {
    let task: TaskItem; var detailWhy = ""; var detailNeed = ""
    @ObservedObject var s: IdeStore
    var body: some View {
        let providerId = Composer.inferredProvider(for: task).isEmpty ? s.provider : Composer.inferredProvider(for: task)
        let whyText = TaskOutcomeWorkspaceView.stripBlockedPrefix(detailWhy.isEmpty ? task.why : detailWhy)
        let needText = TaskOutcomeWorkspaceView.stripBlockedPrefix(detailNeed.isEmpty ? task.need : detailNeed)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Circle().fill(Ink.alert).frame(width: 6, height: 6)
                Text("Needs attention").font(Ink.metaFont(.medium)).foregroundStyle(Ink.alert)
            }
            if !whyText.isEmpty {
                Text(whyText).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            if !needText.isEmpty && (whyText.isEmpty || !TaskOutcomeWorkspaceView.isDuplicateWaitingCopy(needText, of: [whyText])) {
                Text(needText).font(Ink.bodyFont).foregroundStyle(Ink.muted).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            if task.agentRole != "external" {
                if task.isProviderError {
                    let alts = s.providers.filter { $0.signedIn }.sorted { $0.id == providerId && $1.id != providerId }
                    if !alts.isEmpty {
                        HStack(spacing: 8) { ForEach(alts) { alt in Button(alt.id == providerId ? "Retry with \(alt.label)" : "Switch to \(alt.label) & retry") { s.updateTaskConfig(provider: alt.id, resume: true) }.buttonStyle(Pill(primary: alt.id == providerId)) } }
                    }
                } else { Button("Continue") { s.updateTaskConfig(provider: providerId, resume: true) }.buttonStyle(Pill(primary: true)) }
            } else {
                let ext = Composer.externalWakeActionKind(for: task, localAgySignedIn: s.localAgySignedIn)
                if !ext.isEmpty {
                    HStack(spacing: 8) {
                        if ext == "agy_sign_in" || !s.localAgySignedIn {
                            Button { s.signInLocalAgyCli() } label: { HStack(spacing: 6) { if s.signingInLocalAgy { Spinner() }; Text(s.signingInLocalAgy ? "Waiting for sign-in…" : "Sign in to Antigravity") } }.buttonStyle(Pill(primary: true)).disabled(s.signingInLocalAgy)
                        }
                        Button { s.retryExternalWakes() } label: { HStack(spacing: 6) { if s.retryingExternalWakes { Spinner() }; Text(s.retryingExternalWakes ? "Delivering…" : "Deliver now") } }.buttonStyle(Pill(primary: ext == "retry_wake" && s.localAgySignedIn)).disabled(s.retryingExternalWakes || s.signingInLocalAgy)
                    }
                }
            }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading).background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.alertLine))
    }
}

struct TaskOutcomeWorkspaceView: View {
    let item: TaskItem; var sessionTasks: [TaskItem] = []; let keptUnread: Bool; var centeredMaxWidth: CGFloat? = nil
    var showInlineDecisionSubmit = false
    @ObservedObject var s: IdeStore
    let onQuote: (String) -> Void; var onPickElement: ((WorkspaceElementRef) -> Void)? = nil; var onSelectTask: ((Int) -> Void)? = nil
    let onToggleKeepUnread: () -> Void
    @State private var showOriginalQuote = false; @State private var showRecalled = false
    @State private var expandedRecalledIds: Set<String> = []; @State private var openRecalledMenuId: String? = nil
    @State private var showEarlierRevisions = false; @State private var showSteps = false
    @State private var expandedStepIds: Set<Int> = []; @State private var htmlLoading = false; @State private var loadTimedOut = false
    @State private var pinnedRev: Int? = nil

    struct OutcomeRevisionViewState: Equatable {
        let history: [TaskOutcomeRevision]; let displayed, latest: TaskOutcomeRevision?; let selectedRev: Int?; let showAll, hasNewerUpdate: Bool
    }
    static func resolveDisplayedRevision(history: [TaskOutcomeRevision], pinnedRev: Int?, showAll: Bool) -> OutcomeRevisionViewState {
        let clean = TaskOutcomeRevision.deduplicateHistory(history)
        guard let latest = clean.last else { return OutcomeRevisionViewState(history: [], displayed: nil, latest: nil, selectedRev: nil, showAll: false, hasNewerUpdate: false) }
        if showAll { return OutcomeRevisionViewState(history: clean, displayed: latest, latest: latest, selectedRev: nil, showAll: true, hasNewerUpdate: false) }
        if let pin = pinnedRev, let m = clean.first(where: { $0.rev == pin }) { return OutcomeRevisionViewState(history: clean, displayed: m, latest: latest, selectedRev: m.rev, showAll: false, hasNewerUpdate: latest.rev > m.rev) }
        return OutcomeRevisionViewState(history: clean, displayed: latest, latest: latest, selectedRev: latest.rev, showAll: false, hasNewerUpdate: false)
    }
    static func revisionHeaderLabel(rev: TaskOutcomeRevision, isLatest: Bool, nowMs: Int64) -> String {
        let tag = (isLatest || rev.isCurrent) ? "Latest" : "v\(rev.rev)", rel = rev.at > 0 ? IdeStore.ago(nowMs, rev.at) : ""
        guard !rel.isEmpty else { return tag }
        return "\(tag) — \((rel == "now" || rel.hasSuffix("ago") || rel.contains(" ")) ? rel : "\(rel) ago")"
    }
    private func syncPinnedRevision(for detail: TaskOutcomeDetail?, itemUpdated: Int64) {
        guard pinnedRev == nil, let detail else { return }
        let clean = TaskOutcomeRevision.deduplicateHistory(detail.outcomeHistory)
        guard let latest = clean.last else { return }
        if itemUpdated > 0 && detail.updated > 0 && detail.updated < itemUpdated { return }
        let nonempty: (String) -> Bool = { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if clean.count > 1 || [latest.outcome, latest.outcomeHtml, latest.outcomeDiff, latest.why, latest.need].contains(where: nonempty) { pinnedRev = latest.rev }
    }
    private var taskProjectSlug: String? {
        let slug = CalmRailModel.canonicalProjectSlug(item.project, projects: s.projects)
        return slug.isEmpty ? nil : slug
    }
    private var taskBaseDir: String? { s.resolvedProjectBaseDir(slug: taskProjectSlug ?? "") }
    private func commitPickedElement(_ ref: WorkspaceElementRef) {
        if let onPickElement { onPickElement(ref) } else { onQuote(ref.markdownQuote) }
    }
    private func openOutcomeFileDiff(_ path: String, _ slice: String) {
        _ = s.openFileTab(path: path, projectSlug: taskProjectSlug, baseDir: taskBaseDir, inlineDiff: slice.isEmpty ? nil : slice, preferDiff: true)
    }
    @ViewBuilder private func outcomeLabeled(_ label: String, markdown: String) -> some View {
        if !markdown.isEmpty { VStack(alignment: .leading, spacing: 5) { Text(label).font(Ink.metaFont(.semibold)).foregroundStyle(Ink.honey); RichOutcomeView(markdown: markdown, baseDir: taskBaseDir, projectSlug: taskProjectSlug, onQuote: onQuote, onPickElement: commitPickedElement, onOpenLink: { s.openHiveTarget($0, projectSlug: taskProjectSlug, baseDir: taskBaseDir) }, onOpenFileDiff: openOutcomeFileDiff) } }
    }
    @ViewBuilder private func outcomeEmbed(html: String, path: String, version: Int64, loading: Binding<Bool>) -> some View {
        if !html.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let widgetLabel = CalmRailModel.cleanTitle(item.title.isEmpty ? "HTML widget" : item.title)
            TaskDashboard(id: item.id, version: version, customPath: path, loading: loading, onQuote: onQuote, onPickElement: commitPickedElement)
                .frame(minHeight: 380, idealHeight: 500)
                .background(Ink.card, in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line))
                .contextMenu {
                    Button("Quote widget") {
                        commitPickedElement(WorkspaceElementRef(label: widgetLabel, selector: "widget", tag: "widget", text: widgetLabel, frameHref: path, cropPath: ""))
                    }
                }
        }
    }
    @ViewBuilder private func outcomeDiffBlock(_ diff: String) -> some View {
        if !diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            DiffOutcomeView(diff: diff, onOpenFileDiff: openOutcomeFileDiff, onQuote: onQuote, onPickElement: commitPickedElement).padding(.top, 22)
        }
    }

    static func cleanDisplayDuration(_ raw: String) -> String {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return "" }
        if t.range(of: #"^(?:took\s+)?[0-4]s$"#, options: [.regularExpression, .caseInsensitive]) != nil { return "" }
        if let r = t.range(of: #"^[0-4]s\s*/\s*"#, options: [.regularExpression, .caseInsensitive]) {
            return String(t[r.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return t
    }

    static func sidebarIconName(for item: TaskItem, hasUnmetDeps: Bool = false) -> String {
        if item.status == "waiting_on" || (hasUnmetDeps && item.status != "done" && item.status != "needs") { return "clock" }
        return item.status == "done" ? "checkmark.circle.fill" : (item.status == "needs" ? "exclamationmark.circle.fill" : "circle")
    }
    static func upNextSummary(for item: TaskItem, unmetDeps: [TaskItem]) -> String? {
        guard item.status == "waiting_on" || (!unmetDeps.isEmpty && item.status != "done") else { return nil }
        return unmetDeps.isEmpty ? "Up next" : "Up next — after \(unmetDeps.map(\.title).joined(separator: ", "))"
    }
    static func stripBlockedPrefix(_ raw: String) -> String { raw.replacingOccurrences(of: #"^\s*\[blocked\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive]).trimmingCharacters(in: .whitespacesAndNewlines) }
    static func isDuplicateWaitingCopy(_ candidate: String, of references: [String]) -> Bool {
        let norm: (String) -> String = { var s = stripBlockedPrefix($0).replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); while s.hasSuffix("…") || s.hasSuffix(".") { s.removeLast() }; return s.trimmingCharacters(in: .whitespacesAndNewlines) }
        let c = norm(candidate); guard !c.isEmpty else { return true }
        return references.contains {
            let r = norm($0)
            guard !r.isEmpty else { return false }
            if c == r || r.hasPrefix(c) || (c.count >= 20 && r.contains(c)) { return true }
            if r.count >= 40 && c.hasPrefix(r) { return true }
            return c.count <= r.count + 24 && (c.hasPrefix(r) || (r.count >= 20 && c.contains(r)))
        }
    }
    static func isLeadYieldProgress(_ raw: String) -> Bool {
        let low = stripBlockedPrefix(raw).lowercased()
        return low == "waiting on running subagents" || low.hasPrefix("waiting on subagents")
    }
    static func strictSubagentLiveLine(_ sub: SubagentItem, taskTitle: String = "") -> String {
        let generic: Set<String> = ["", "completed", "inprogress", "in_progress", "running", "working", "done", "pending", "closed", "stopped"]
        for raw in [sub.activity, sub.summary] {
            let trimmed = stripBlockedPrefix(raw)
            let clean = (SubagentHistoryBody.compactFailoverNote(trimmed) ?? trimmed).trimmingCharacters(in: .whitespacesAndNewlines)
            if !clean.isEmpty && !generic.contains(clean.lowercased()) && !isLeadYieldProgress(clean) && !isDuplicateWaitingCopy(clean, of: [sub.name, taskTitle]) { return clean }
        }
        return ""
    }
    static func waitingDisplay(item: TaskItem, detail: TaskOutcomeDetail?, isLoading: Bool = false, hasInlineErrorCard: Bool = false) -> (showWhy: String, showNeed: String, bodyText: String, hasClarifyCard: Bool, liveProgress: String) {
        let detailOutcome = detail?.outcome ?? "", rawOutcome = !detailOutcome.isEmpty ? detailOutcome : (item.status == "needs" && isLoading && !item.outcomeComplete ? "" : item.outcome), cleanProg = stripBlockedPrefix(item.progress)
        let pollutedYield = item.status != "done" && item.status != "needs" && item.completedAt <= 0 && isLeadYieldProgress(cleanProg)
        let fullOutcome = pollutedYield ? "" : rawOutcome
        guard item.status == "needs" else { return ("", "", fullOutcome, false, (item.status != "done" && !cleanProg.isEmpty && !isLeadYieldProgress(cleanProg) && !isDuplicateWaitingCopy(cleanProg, of: [fullOutcome, item.title])) ? cleanProg : "") }
        if item.hasPendingApproval { return ("", "", stripBlockedPrefix(fullOutcome), false, "") }
        let hasOwnClarify = item.clarifyTaskId == 0 || item.clarifyTaskId == item.id
        let prompt = item.decisionPrompt, hasClarify = hasOwnClarify && !item.effectiveNeedsIsError && (!item.clarifyFields.isEmpty || (item.workspaceDecision && (!item.clarifyOptions.isEmpty || !item.question.isEmpty || !prompt.isEmpty)))
        let cleanWhy = stripBlockedPrefix((detail?.why.isEmpty == false) ? detail!.why : item.why), cleanNeed = stripBlockedPrefix((detail?.need.isEmpty == false) ? detail!.need : item.need)
        let suppressForErrCard = hasInlineErrorCard && item.effectiveNeedsIsError
        let showWhy = (!suppressForErrCard && !cleanWhy.isEmpty && !(hasClarify && isDuplicateWaitingCopy(cleanWhy, of: [item.why, prompt]))) ? cleanWhy : ""
        let showNeed = (!suppressForErrCard && !cleanNeed.isEmpty && !isDuplicateWaitingCopy(cleanNeed, of: [showWhy]) && !(hasClarify && isDuplicateWaitingCopy(cleanNeed, of: [prompt]))) ? cleanNeed : ""
        let refs = [cleanNeed, cleanWhy, prompt], cleanOutcome = stripBlockedPrefix(fullOutcome), detailPending = isLoading || detail == nil || (item.updated > 0 && detail!.updated < item.updated)
        let bodyText = !cleanOutcome.isEmpty ? (isDuplicateWaitingCopy(cleanOutcome, of: refs) ? "" : cleanOutcome) : (detailPending ? "" : ((!cleanProg.isEmpty && cleanProg.count < 225 && !cleanProg.hasSuffix("…") && !isDuplicateWaitingCopy(cleanProg, of: refs)) ? cleanProg : ""))
        return (showWhy, showNeed, bodyText, hasClarify, "")
    }
    static func foldSteps(for item: TaskItem, detail: TaskOutcomeDetail?, sessionSubagents: [SubagentItem] = []) -> (activeSubs: [SubagentItem], rows: [(step: TaskLogStep, sub: SubagentItem?)]) {
        let normP: (String) -> String = { String($0.split(whereSeparator: \.isWhitespace).joined(separator: " ").prefix(64)) }, isTmp: (String) -> Bool = { $0.hasPrefix("toolu_") || $0.hasPrefix("call_") || $0.hasPrefix("sub-") }, isGen: (String) -> Bool = { ["", "completed", "inprogress", "in_progress", "running", "working", "done", "pending", "closed", "stopped"].contains($0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
        var rows: [(step: TaskLogStep, sub: SubagentItem?)] = [], idMap: [String: Int] = [:], subs: [(rowIdx: Int, id: String, cid: String, name: String, st: String, prompt: String, sum: String, model: String, eff: String, at: Int64, step: TaskLogStep)] = []
        for st in detail?.steps ?? [] {
            guard st.who == "subagent", let d = st.text.data(using: .utf8), let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else { rows.append((st, nil)); continue }
            let sOf: (String) -> String = { (o[$0] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }; let (id, cid, nm, rawSt, pr, sum, md, ef) = (sOf("id"), sOf("call_id"), sOf("name"), sOf("status").isEmpty ? "working" : sOf("status"), sOf("prompt"), sOf("summary"), sOf("model"), sOf("effort")); let k = id.isEmpty ? "s-\(st.id)" : id, np = normP(pr)
            if let i = idMap[k] ?? (!cid.isEmpty ? idMap[cid] : nil) ?? (np.count >= 16 ? subs.firstIndex(where: { (isTmp($0.id) || isTmp(k)) && normP($0.prompt) == np }) : nil) {
                if !isTmp(k) && isTmp(subs[i].id) { subs[i].id = k }; idMap[k] = i; if !cid.isEmpty { idMap[cid] = i; subs[i].cid = cid }; if !nm.isEmpty && nm != "Subagent" && (subs[i].name.isEmpty || subs[i].name == "Subagent") { subs[i].name = nm }; if !rawSt.isEmpty && (rawSt != "working" || !["done", "error"].contains(subs[i].st) || st.at > subs[i].at + 2_000) { subs[i].st = rawSt }; if !isGen(sum) { subs[i].sum = sum }; if pr.count > subs[i].prompt.count { subs[i].prompt = pr }; if !md.isEmpty { subs[i].model = md }; if !ef.isEmpty { subs[i].eff = ef }; if st.at >= subs[i].at { subs[i].at = st.at; subs[i].step = st }
            } else { idMap[k] = subs.count; if !cid.isEmpty { idMap[cid] = subs.count }; subs.append((rows.count, k, cid, nm.isEmpty ? "Subagent" : nm, rawSt, pr, isGen(sum) ? "" : sum, md, ef, st.at, st)); rows.append((st, nil)) }
        }
        var built: [SubagentItem] = []
        for e in subs {
            let np = normP(e.prompt), live = sessionSubagents.first(where: { $0.id == e.id || (!e.cid.isEmpty && $0.id == e.cid) || (np.count >= 16 && normP($0.prompt) == np) || (!e.name.isEmpty && e.name != "Subagent" && $0.name == e.name && sessionSubagents.filter({ $0.name == e.name }).count == 1) })
            let sub = SubagentItem(id: live?.id ?? e.id, kind: live?.kind ?? "inner", name: (live?.name.isEmpty == false && live?.name != "Subagent") ? live!.name : e.name, status: live.map { ($0.status != "working" || !["done", "error"].contains(e.st) || $0.updated >= e.at) ? $0.status : e.st } ?? e.st, prompt: (live?.prompt.count ?? 0) > e.prompt.count ? live!.prompt : e.prompt, summary: live.flatMap { !isGen($0.liveLine) ? $0.liveLine : nil } ?? e.sum, activity: live?.activity ?? e.sum, device: live?.device ?? "", model: live?.model.isEmpty == false ? live!.model : e.model, effort: live?.effort.isEmpty == false ? live!.effort : e.eff, taskId: live?.taskId ?? 0, updated: max(e.at, live?.updated ?? 0), hasHistory: live?.hasHistory ?? true)
            built.append(sub); rows[e.rowIdx] = (TaskLogStep(id: e.step.id, at: sub.updated, who: e.step.who, text: e.step.text), sub)
        }
        var active = SubagentItem.sorted(built.filter { item.status != "done" && $0.isWorking })
        if item.status != "done" && active.isEmpty && item.progress.hasPrefix("Subagent") { active = SubagentItem.sorted(sessionSubagents.filter { $0.isWorking && !$0.name.isEmpty && item.progress.contains($0.name) }) }
        return (active, rows)
    }

    static func inlineDecision(for item: TaskItem, dashboard: Bool, allTasks: [TaskItem], answeredKey: String?, pendingApprovals: [ApprovalItem] = []) -> TaskItem? {
        guard item.clarifyTaskId == 0 || item.clarifyTaskId == item.id else { return nil }
        if let dec = Composer.activeDecision(dashboard: dashboard, sessionTask: nil, selectedOutcomeTask: item, allTasks: allTasks, answeredKey: answeredKey, pendingApprovals: pendingApprovals), dec.id == item.id {
            return dec
        }
        guard dashboard, item.status == "needs", !item.clarifyFields.isEmpty, !item.effectiveNeedsIsError, !Composer.hasMatchingApproval(item, in: pendingApprovals) else { return nil }
        return answeredKey == Composer.clarifyKey(for: item) ? nil : item
    }

    static func resolvedBackingSubagent(for item: TaskItem, detail: TaskOutcomeDetail?, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> SubagentItem? {
        guard item.status != "done", item.status != "dropped" else { return nil }
        if let det = detail?.activeSubagent, det.isWorking || det.status.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return det }
        return CalmRailModel.activeBackingSubagentItem(for: item, allTasks: allTasks, subagents: subagents, projects: projects)
    }
    static func resolvedStatusLabel(for item: TaskItem, detail: TaskOutcomeDetail?, allTasks: [TaskItem] = [], subagents: [SubagentItem] = [], projects: [ProjectItem] = []) -> String {
        if item.status == "done" { return "Done" }
        if resolvedBackingSubagent(for: item, detail: detail, allTasks: allTasks, subagents: subagents, projects: projects) != nil || item.status == "working" { return "In progress" }
        if item.status == "waiting_on" { return "Up next" }
        if item.status == "needs" && item.effectiveNeedsIsError { return "Needs attention" }
        if item.status == "needs" { return item.needsKind == "parent" || item.needsKind == "harness" ? item.needsStatusLabel : "Waiting on you" }
        return item.status == "idle" ? "Paused" : "Queued"
    }

    var body: some View {
        let detail = s.taskOutcomes[item.id], isDone = item.status == "done", isNeeds = item.status == "needs", isWaitingOn = item.status == "waiting_on", isWorking = item.status == "working", isUnread = IdeStore.isPanelTaskUnread(item)
        let isErr = isNeeds && item.effectiveNeedsIsError
        let backingSub = Self.resolvedBackingSubagent(for: item, detail: detail, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects), isSubBackedWorking = backingSub != nil
        let revState = Self.resolveDisplayedRevision(history: detail?.outcomeHistory ?? [], pinnedRev: pinnedRev, showAll: false)
        let archivedRev: TaskOutcomeRevision? = (!revState.showAll && revState.displayed?.isCurrent == false) ? revState.displayed : nil
        let fullHtml = archivedRev?.outcomeHtml ?? (detail?.outcomeHtml ?? ""), fullDiff = archivedRev?.outcomeDiff ?? (detail?.outcomeDiff ?? ""), fullQuote = (detail?.quote.isEmpty == false) ? detail!.quote : item.quote
        let htmlPath = (archivedRev.map { $0.id > 0 ? "/api/tasks/\(item.id)/outcome/view?rev=\($0.id)" : "/api/tasks/\(item.id)/outcome/view" }) ?? "/api/tasks/\(item.id)/outcome/view"
        let htmlVersion: Int64 = archivedRev.map { $0.id > 0 ? Int64($0.id) : max($0.at, 1) } ?? max(detail?.updated ?? 0, item.updated, 1)
        let isFetching = s.loadingTaskOutcomes.contains(item.id), showInlineErrCard = isErr && !item.hasPendingApproval && showInlineDecisionSubmit
        let w = Self.waitingDisplay(item: item, detail: detail, isLoading: isFetching, hasInlineErrorCard: showInlineErrCard)
        let archWhy = archivedRev.map { Self.stripBlockedPrefix($0.why) } ?? ""
        let archNeed = archivedRev.map { Self.stripBlockedPrefix($0.need) } ?? ""
        let showWhy = archivedRev != nil ? ((!archWhy.isEmpty && !Self.isDuplicateWaitingCopy(archWhy, of: [archivedRev!.outcome])) ? archWhy : "") : w.showWhy
        let showNeed = archivedRev != nil ? ((!archNeed.isEmpty && !Self.isDuplicateWaitingCopy(archNeed, of: [archWhy, archivedRev!.outcome])) ? archNeed : "") : w.showNeed
        let bodyText = archivedRev?.outcome ?? w.bodyText, hasClarifyCard = archivedRev == nil && w.hasClarifyCard
        let folded = Self.foldSteps(for: item, detail: detail, sessionSubagents: s.subagents), stepRows = TaskStepDisplayHelpers.coalesceStepRows(folded.rows)
        let activeSubs: [SubagentItem] = (backingSub.map { [$0] } ?? []) + folded.activeSubs.filter { sub in backingSub.map { $0.id != sub.id && (sub.taskId <= 0 || $0.taskId != sub.taskId) } ?? true }
        let inlineDecision = Self.inlineDecision(for: item, dashboard: s.dashboard, allTasks: s.tasks, answeredKey: s.answeredClarifyKey, pendingApprovals: s.approvals)
        let statusLabel = Self.resolvedStatusLabel(for: item, detail: detail, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects)
        let statusColor: Color = isDone ? Ink.good : (isErr ? Ink.alert : ((isNeeds || isWorking || isSubBackedWorking) ? Ink.honey : Ink.muted))
        let durText = Self.cleanDisplayDuration(CalmRailModel.compactDurationSummary(for: item, now: s.now, allTasks: s.allTasks, subagents: s.subagents, projects: s.projects, backingSub: backingSub, detailStartedAt: detail?.startedAt ?? 0, detailCompletedAt: detail?.completedAt ?? 0))
        let latestActivityAt = max(item.updated, backingSub?.updated ?? 0, stepRows.last?.step.at ?? 0)
        let agoRaw = latestActivityAt > 0 ? IdeStore.ago(s.now, latestActivityAt) : ""
        let agoText = (isWorking || isSubBackedWorking || agoRaw.isEmpty) ? "" : ((agoRaw == "now" || agoRaw.hasSuffix("ago") || agoRaw.contains(" ")) ? agoRaw : "\(agoRaw) ago")
        let depIds = !(detail?.dependsOn ?? []).isEmpty ? (detail?.dependsOn ?? []) : item.dependsOn
        let depTitles = !(detail?.dependsOnTitles ?? []).isEmpty ? (detail?.dependsOnTitles ?? []) : item.dependsOnTitles
        let lookupDep: (Int) -> TaskItem? = { did in sessionTasks.first(where: { $0.id == did }) ?? s.allTasks.first(where: { $0.id == did }) ?? s.tasks.first(where: { $0.id == did }) }
        let blockingDeps: [(id: Int, label: String)] = depIds.enumerated().compactMap { idx, did in
            if let bTid = backingSub?.taskId, bTid > 0, did == bTid { return nil }
            let depTask = lookupDep(did); if depTask?.status == "done" { return nil }
            let fallbackTitle = idx < depTitles.count ? depTitles[idx].trimmingCharacters(in: .whitespacesAndNewlines) : ""
            return (did, CalmRailModel.cleanTitle(depTask?.title.isEmpty == false ? depTask!.title : (!fallbackTitle.isEmpty ? fallbackTitle : "Prerequisite task")))
        }
        let controls: [TaskSettingControl] = detail?.controls ?? []
        let earlierRevs: [TaskOutcomeRevision] = revState.history.filter { $0.rev < (revState.displayed?.rev ?? 0) }
        let deltaRecalled: [TaskRecalledItem] = (detail?.recalled ?? []).filter { $0.source == "influence" }
        let detailMissing = detail == nil || (item.updated > 0 && detail!.updated < item.updated)
        let hasPinnedContent = pinnedRev != nil && revState.displayed != nil && (!bodyText.isEmpty || !fullHtml.isEmpty || !fullDiff.isEmpty)
        let stale = !hasPinnedContent && archivedRev == nil && (!item.outcomeComplete || (isNeeds && (detail?.outcome.isEmpty != false) && item.outcome.isEmpty)) && detailMissing
        let timedOut = loadTimedOut && stale
        let showQuietProgress = activeSubs.isEmpty && !isSubBackedWorking && bodyText.isEmpty && fullHtml.isEmpty && fullDiff.isEmpty && !w.liveProgress.isEmpty
        let primarySubNames: Set<String> = Set(activeSubs.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }.filter { !$0.isEmpty } + [detail?.activeSubagent?.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""].filter { !$0.isEmpty })
        let hasOutcomeAbove = !bodyText.isEmpty || !fullHtml.isEmpty || !fullDiff.isEmpty || !showWhy.isEmpty || !showNeed.isEmpty
        let showSecondaryHair = !earlierRevs.isEmpty || !deltaRecalled.isEmpty || !stepRows.isEmpty || (!fullQuote.isEmpty && fullQuote.trimmingCharacters(in: .whitespacesAndNewlines) != item.title.trimmingCharacters(in: .whitespacesAndNewlines))

        ScrollViewReader { scrollProxy in
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    outcomeHeaderSection(statusLabel: statusLabel, statusColor: statusColor, durText: durText, agoText: agoText, isDone: isDone, isNeeds: isNeeds, isUnread: isUnread, isWaitingOn: isWaitingOn, inlineDecision: inlineDecision, blockingDeps: blockingDeps, scrollProxy: scrollProxy)
                        .padding(.bottom, 16)
                    Hair().opacity(0.65).padding(.bottom, 20)

                    VStack(alignment: .leading, spacing: 20) {
                        outcomeControlsSection(controls)
                        if revState.hasNewerUpdate, let latest = revState.latest { outcomeNewerBanner(latest: latest) }
                        if isNeeds || archivedRev != nil {
                            outcomeLabeled("Context", markdown: showWhy)
                            outcomeLabeled("Waiting on", markdown: showNeed)
                        }
                        outcomeEmbed(html: fullHtml, path: htmlPath, version: htmlVersion, loading: $htmlLoading)
                        outcomeBodyContent(bodyText: bodyText, fullHtml: fullHtml, fullDiff: fullDiff, showQuietProgress: showQuietProgress, liveProgress: w.liveProgress, activeSubs: activeSubs, isFetching: isFetching, stale: stale, timedOut: timedOut, isNeeds: isNeeds, isDone: isDone, isWaitingOn: isWaitingOn, isSubBackedWorking: isSubBackedWorking, hasClarifyCard: hasClarifyCard, archivedRev: archivedRev, showWhy: showWhy, showNeed: showNeed, inlineDecision: inlineDecision)
                        if let dec = inlineDecision {
                            if !dec.clarifyFields.isEmpty { StructuredReviewCard(task: dec, s: s, hasOutcomeAbove: hasOutcomeAbove).id("inline-decision").padding(.top, 4) }
                            else { ComposerDecisionCard(task: dec, selection: $s.selectedClarifyOption, inline: true, hasOutcomeAbove: hasOutcomeAbove).id("inline-decision").padding(.top, 4) }
                        } else if showInlineErrCard {
                            InlineNeedsErrorCard(task: item, detailWhy: detail?.why ?? "", detailNeed: detail?.need ?? "", s: s).id("inline-decision").padding(.top, 4)
                        }
                    }

                    if showSecondaryHair {
                        Hair().opacity(0.65).padding(.top, 24).padding(.bottom, 16)
                        outcomeSecondarySection(earlierRevs: earlierRevs, revState: revState, deltaRecalled: deltaRecalled, stepRows: stepRows, primarySubNames: primarySubNames, fullQuote: fullQuote)
                    }
                }
                .frame(maxWidth: centeredMaxWidth ?? .infinity, alignment: .leading)
                .padding(.horizontal, 24).padding(.vertical, 22)
                .frame(maxWidth: .infinity)
            }
            .scrollIndicators(.never)
            .background(Ink.bg)
        }
        }
        .background(Ink.bg)
        .onAppear {
            s.activeOutcomeTaskId = item.id; loadTimedOut = false; syncPinnedRevision(for: s.taskOutcomes[item.id], itemUpdated: item.updated)
            if (isWorking || isSubBackedWorking) && bodyText.isEmpty && fullHtml.isEmpty && fullDiff.isEmpty { showSteps = true }
        }
        .onChange(of: item.id) { _, next in
            s.activeOutcomeTaskId = next; loadTimedOut = false; pinnedRev = nil; showEarlierRevisions = false; showSteps = (isWorking || isSubBackedWorking) && bodyText.isEmpty && fullHtml.isEmpty && fullDiff.isEmpty
            syncPinnedRevision(for: s.taskOutcomes[next], itemUpdated: item.updated)
        }
        .onChange(of: s.taskOutcomes[item.id]?.updated) { _, _ in loadTimedOut = false; syncPinnedRevision(for: s.taskOutcomes[item.id], itemUpdated: item.updated) }
        .onChange(of: s.taskOutcomes[item.id]?.outcomeHistory) { _, _ in syncPinnedRevision(for: s.taskOutcomes[item.id], itemUpdated: item.updated) }
        .onDisappear { if s.activeOutcomeTaskId == item.id { s.activeOutcomeTaskId = nil } }
        .task(id: "\(item.id)-\(item.updated)-\(backingSub?.updated ?? 0)") {
            loadTimedOut = false
            let wantTs = max(item.updated, backingSub?.updated ?? 0)
            let curTs = max(s.taskOutcomes[item.id]?.updated ?? 0, s.taskOutcomes[item.id]?.activeSubagent?.updated ?? 0)
            if (s.taskOutcomes[item.id] == nil || (wantTs > 0 && curTs < wantTs)) && !s.loadingTaskOutcomes.contains(item.id) {
                s.fetchTaskOutcome(item.id, force: s.taskOutcomes[item.id] != nil)
            }
        }
        .task(id: "timeout-\(item.id)-\(item.updated)-\(s.loadingTaskOutcomes.contains(item.id))") {
            guard s.loadingTaskOutcomes.contains(item.id) else { return }
            try? await Task.sleep(for: .seconds(10))
            guard !Task.isCancelled else { return }
            if s.loadingTaskOutcomes.contains(item.id) { loadTimedOut = true }
        }
    }

    @ViewBuilder private func outcomeHeaderSection(statusLabel: String, statusColor: Color, durText: String, agoText: String, isDone: Bool, isNeeds: Bool, isUnread: Bool, isWaitingOn: Bool, inlineDecision: TaskItem?, blockingDeps: [(id: Int, label: String)], scrollProxy: ScrollViewProxy) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(CalmRailModel.cleanTitle(item.title.isEmpty ? item.displayTitle : item.title))
                    .font(Ink.titleFont).foregroundStyle(Ink.text).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 12) {
                    Button { s.speakTaskOutcome(item) } label: {
                        HStack(spacing: 4) {
                            Image(systemName: s.ttsSpeaking ? "stop.fill" : "speaker.wave.2").font(.system(size: 11))
                            Text(s.ttsSpeaking ? "Stop" : "Listen").font(Ink.metaFont(.medium))
                            Text("⌘L").font(mono(9.5)).foregroundStyle(s.ttsSpeaking ? Ink.alert.opacity(0.8) : Ink.faint)
                        }.foregroundStyle(s.ttsSpeaking ? Ink.alert : Ink.muted).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor().keyboardShortcut("l", modifiers: .command).help(s.ttsSpeaking ? "Stop reading aloud (⌘L or Esc)" : "Read this outcome out loud (⌘L)")
                    if isDone || isNeeds {
                        Button {
                            if isUnread { if keptUnread { onToggleKeepUnread() }; s.markPanelTaskReadImmediately(item.id) }
                            else { s.recordOptimisticUnread(item.id); onToggleKeepUnread() }
                        } label: {
                            Text(isUnread ? "Mark read" : "Mark unread").font(Ink.metaFont(.medium))
                                .foregroundStyle(isUnread ? Ink.honey : Ink.muted).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor().help(isUnread ? "Mark this task as read" : "Mark this task as unread")
                    } else {
                        Button { s.settleTask(item.id) } label: {
                            Text("Mark done").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                }.fixedSize()
            }
            HStack(spacing: 12) {
                Text(statusLabel).font(Ink.metaFont(.medium)).foregroundStyle(statusColor)
                if !durText.isEmpty { Text(durText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                if !agoText.isEmpty { Text(agoText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                if let dec = inlineDecision {
                    let picked = s.selectedClarifyOption.flatMap { dec.clarifyOptions.contains($0) ? $0 : nil }
                    Button { withAnimation(.easeOut(duration: 0.2)) { scrollProxy.scrollTo("inline-decision", anchor: .bottom) } } label: {
                        Text(picked != nil ? "Choice selected" : (!dec.clarifyFields.isEmpty ? "Review" : (dec.clarifyOptions.isEmpty ? "Reply needed" : "Decision"))).font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey)
                    }.buttonStyle(HandPlain()).handCursor().help("Jump to pending decision below")
                }
                Spacer(minLength: 0)
            }
            if (isWaitingOn || !blockingDeps.isEmpty) && !blockingDeps.isEmpty {
                HStack(spacing: 4) {
                    Text("Waiting on").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    ForEach(Array(blockingDeps.enumerated()), id: \.element.id) { idx, dep in
                        Button {
                            if let onSelectTask, sessionTasks.contains(where: { $0.id == dep.id }) { onSelectTask(dep.id) } else { s.openHiveTarget("hive://task/\(dep.id)") }
                        } label: {
                            Text(idx + 1 < blockingDeps.count ? "\(dep.label)," : dep.label)
                                .font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).underline().lineLimit(1)
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                    Spacer(minLength: 0)
                }
            }
        }
    }

    @ViewBuilder private func outcomeControlsSection(_ controls: [TaskSettingControl]) -> some View {
        if !controls.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: "slider.horizontal.3").font(.system(size: 11)).foregroundStyle(Ink.honey)
                    Text("Quick Settings for This Task").font(Ink.metaFont(.semibold)).foregroundStyle(Ink.muted)
                }
                ForEach(controls) { ctrl in
                    HStack(alignment: .center, spacing: 12) {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(ctrl.title).font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.text).textSelection(.enabled)
                                if !ctrl.active && !ctrl.currentText.isEmpty { Text("Now: \(ctrl.currentText)").font(Ink.metaFont).foregroundStyle(Ink.faint) }
                            }
                            if !ctrl.detail.isEmpty { Text(ctrl.detail).font(Ink.metaFont).foregroundStyle(Ink.muted).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                        HStack(spacing: 6) {
                            if ctrl.active { Button("Undo") { s.applyTaskSetting(key: ctrl.key, value: ctrl.undoValue, taskId: item.id) }.buttonStyle(Pill()).fixedSize() }
                            else { Button(ctrl.buttonLabel) { s.applyTaskSetting(key: ctrl.key, value: ctrl.targetValue, extraJson: ctrl.extraJson, taskId: item.id) }.buttonStyle(Pill(primary: true)).fixedSize() }
                            Button("Settings") { s.openHiveTarget("hive://settings?tab=\(ctrl.section)") }.buttonStyle(Pill()).fixedSize()
                        }
                    }
                    .padding(.horizontal, 12).padding(.vertical, 10).background(Ink.card, in: RoundedRectangle(cornerRadius: 10))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(ctrl.active ? Ink.good.opacity(0.4) : Ink.honey.opacity(0.35)))
                }
            }
        }
    }

    private func outcomeNewerBanner(latest: TaskOutcomeRevision) -> some View {
        HStack(spacing: 10) {
            Circle().fill(Ink.honey).frame(width: 6, height: 6)
            Text("New update available").font(Ink.metaFont(.medium)).foregroundStyle(Ink.text)
            Spacer(minLength: 8)
            Button { pinnedRev = latest.rev } label: {
                Text("View latest").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey).padding(.horizontal, 10).frame(height: 28)
                    .background(Ink.card, in: Capsule()).contentShape(Capsule())
            }.buttonStyle(HandPlain()).handCursor()
        }.padding(.horizontal, 12).padding(.vertical, 6).background(Ink.honeyBg, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.honey.opacity(0.35)))
    }

    @ViewBuilder private func outcomeBodyContent(bodyText: String, fullHtml: String, fullDiff: String, showQuietProgress: Bool, liveProgress: String, activeSubs: [SubagentItem], isFetching: Bool, stale: Bool, timedOut: Bool, isNeeds: Bool, isDone: Bool, isWaitingOn: Bool, isSubBackedWorking: Bool, hasClarifyCard: Bool, archivedRev: TaskOutcomeRevision?, showWhy: String, showNeed: String, inlineDecision: TaskItem?) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if showQuietProgress {
                let cleanProg = SubagentHistoryBody.compactFailoverNote(liveProgress) ?? liveProgress
                HStack(spacing: 8) {
                    if item.status == "working" { Spinner() }
                    Text(cleanProg).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(1).textSelection(.enabled)
                }
            }
            ForEach(activeSubs) { sub in
                let subId = sub.id.isEmpty ? "task:\(sub.taskId)" : sub.id, subTitle = sub.name.isEmpty ? "Delegated subagent" : sub.name
                let subStatus = Self.strictSubagentLiveLine(sub, taskTitle: item.title)
                Button { _ = s.openSubagentTab(subId: subId, title: subTitle, taskId: item.id, projectSlug: taskProjectSlug ?? "") } label: {
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 8) {
                            Spinner(accent: true)
                            Text(subTitle).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                            if !sub.model.isEmpty { Text(sub.model).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1) }
                            Spacer(minLength: 0)
                        }
                        if !subStatus.isEmpty {
                            Text(subStatus).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading).padding(.leading, 20)
                        }
                    }.padding(.vertical, 3).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help("Open live subagent transcript in right panel")
            }
            if !bodyText.isEmpty { RichOutcomeView(markdown: bodyText, baseDir: taskBaseDir, projectSlug: taskProjectSlug, onQuote: onQuote, onPickElement: commitPickedElement, onOpenLink: { s.openHiveTarget($0, projectSlug: taskProjectSlug, baseDir: taskBaseDir) }, onOpenFileDiff: openOutcomeFileDiff) }
            if isFetching && stale && !timedOut {
                HStack(spacing: 8) { Spinner(); Text(bodyText.isEmpty ? "Loading full outcome…" : "Loading remaining details…").font(Ink.metaFont).foregroundStyle(Ink.muted) }
            } else if (s.taskOutcomeErrors.contains(item.id) || timedOut) && stale {
                HStack(spacing: 10) {
                    Text(bodyText.isEmpty ? "Couldn’t load the full outcome." : "Showing summary — remaining details couldn’t load.").font(Ink.metaFont).foregroundStyle(Ink.faint)
                    Button("Retry") { loadTimedOut = false; s.fetchTaskOutcome(item.id, force: true) }.buttonStyle(Pill()).fixedSize()
                }
            } else if bodyText.isEmpty && liveProgress.isEmpty && activeSubs.isEmpty && fullHtml.isEmpty && fullDiff.isEmpty && inlineDecision == nil && (archivedRev != nil ? (showWhy.isEmpty && showNeed.isEmpty) : (!isNeeds || (showWhy.isEmpty && showNeed.isEmpty))) {
                Text(archivedRev != nil ? "No details recorded for this update." : (isNeeds ? (item.hasPendingApproval ? "Waiting for your response in the floating approval window." : (hasClarifyCard && !item.clarifyOptions.isEmpty ? "Choose an option below to continue." : "Waiting for your reply below.")) : (isDone ? "Completed with no extra details recorded." : ((isWaitingOn && !isSubBackedWorking) ? "Waiting — starts automatically once its prerequisite finishes." : ((item.status == "working" || isSubBackedWorking) ? "In progress — updates will appear here." : (item.status == "idle" ? "Paused — resume to continue." : "Queued — updates will appear once work starts."))))))
                    .font(Ink.bodyFont).foregroundStyle(Ink.faint)
            }
            outcomeDiffBlock(fullDiff)
        }
    }

    @ViewBuilder private func outcomeSecondarySection(earlierRevs: [TaskOutcomeRevision], revState: OutcomeRevisionViewState, deltaRecalled: [TaskRecalledItem], stepRows: [(step: TaskLogStep, sub: SubagentItem?)], primarySubNames: Set<String>, fullQuote: String) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            if !earlierRevs.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Button { showEarlierRevisions.toggle() } label: {
                        HStack(spacing: 6) {
                            Text("Earlier updates (\(earlierRevs.count))").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                            Spacer()
                            Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(showEarlierRevisions ? 180 : 0))
                        }.contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    if showEarlierRevisions {
                        VStack(alignment: .leading, spacing: 16) {
                            ForEach(Array(earlierRevs.reversed().enumerated()), id: \.element.rev) { rIdx, rev in
                                let isLatest = rev.isCurrent || rev.rev == revState.latest?.rev, rWhy = Self.stripBlockedPrefix(rev.why), rNeed = Self.stripBlockedPrefix(rev.need)
                                VStack(alignment: .leading, spacing: 8) {
                                    if rIdx > 0 { Hair().opacity(0.6) }
                                    Text(Self.revisionHeaderLabel(rev: rev, isLatest: isLatest, nowMs: s.now)).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                    outcomeLabeled("Context", markdown: (!rWhy.isEmpty && !Self.isDuplicateWaitingCopy(rWhy, of: [rev.outcome])) ? rWhy : "")
                                    outcomeLabeled("Waiting on", markdown: (!rNeed.isEmpty && !Self.isDuplicateWaitingCopy(rNeed, of: [rWhy, rev.outcome])) ? rNeed : "")
                                    outcomeEmbed(html: rev.outcomeHtml, path: rev.id > 0 ? "/api/tasks/\(item.id)/outcome/view?rev=\(rev.id)" : "/api/tasks/\(item.id)/outcome/view", version: rev.id > 0 ? Int64(rev.id) : max(rev.at, item.updated, 1), loading: .constant(false))
                                    if !rev.outcome.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { RichOutcomeView(markdown: rev.outcome, baseDir: taskBaseDir, projectSlug: taskProjectSlug, onQuote: onQuote, onPickElement: commitPickedElement, onOpenLink: { s.openHiveTarget($0, projectSlug: taskProjectSlug, baseDir: taskBaseDir) }, onOpenFileDiff: openOutcomeFileDiff) }
                                    outcomeDiffBlock(rev.outcomeDiff)
                                }
                            }
                        }.padding(.top, 4)
                    }
                }.padding(.horizontal, 12).padding(.vertical, 9).background(Ink.card.opacity(0.6), in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
            if !deltaRecalled.isEmpty { outcomeRecalledSection(deltaRecalled) }
            if !stepRows.isEmpty { outcomeStepsSection(stepRows, primarySubNames: primarySubNames) }
            if !fullQuote.isEmpty && fullQuote.trimmingCharacters(in: .whitespacesAndNewlines) != item.title.trimmingCharacters(in: .whitespacesAndNewlines) {
                VStack(alignment: .leading, spacing: 8) {
                    Button { showOriginalQuote.toggle() } label: {
                        HStack(spacing: 5) {
                            Text("Original instruction").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                            Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(showOriginalQuote ? 180 : 0))
                            Spacer()
                        }.contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    if showOriginalQuote { UnifiedMarkdownView(markdown: fullQuote, baseDir: taskBaseDir, projectSlug: taskProjectSlug, onQuote: onQuote, onOpenLink: { s.openHiveTarget($0, projectSlug: taskProjectSlug, baseDir: taskBaseDir) }) }
                }
            }
        }
    }

    private func outcomeRecalledSection(_ deltaRecalled: [TaskRecalledItem]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { showRecalled.toggle() } label: {
                HStack(spacing: 5) {
                    Text("Adapted to \(deltaRecalled.count) preference\(deltaRecalled.count == 1 ? "" : "s")").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(showRecalled ? 180 : 0))
                    Spacer()
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if showRecalled {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(deltaRecalled) { rec in
                        let isExp = expandedRecalledIds.contains(rec.id), showMenu = openRecalledMenuId == rec.id, editTarget = rec.kind == "memory" ? "hive://knowledge?tab=facts" : (rec.itemId > 0 ? "hive://rule/\(rec.itemId)" : "hive://settings?tab=rules")
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(alignment: .center, spacing: 8) {
                                Button { if isExp { expandedRecalledIds.remove(rec.id) } else { expandedRecalledIds.insert(rec.id) } } label: {
                                    Text(rec.title).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(isExp ? nil : 2).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor()
                                Button { openRecalledMenuId = showMenu ? nil : rec.id } label: {
                                    Image(systemName: "ellipsis").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 30, height: 30).background(showMenu ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7))
                                }.buttonStyle(HandPlain()).handCursor().help("More options")
                            }
                            if isExp {
                                if !rec.changedTo.isEmpty { Text(rec.changedTo).font(Ink.metaFont).foregroundStyle(Ink.muted).textSelection(.enabled) }
                                else if !rec.detail.isEmpty { Text(rec.detail).font(Ink.metaFont).foregroundStyle(Ink.muted).textSelection(.enabled) }
                                if !rec.quote.isEmpty { Text("“\(rec.quote)”").font(Ink.metaFont).foregroundStyle(Ink.faint).textSelection(.enabled) }
                            }
                            if showMenu {
                                HStack(spacing: 8) {
                                    Spacer()
                                    Button("Edit in Settings") { openRecalledMenuId = nil; s.openHiveTarget(editTarget) }.buttonStyle(Pill()).fixedSize()
                                    Button(rec.kind == "memory" ? "Forget" : "Remove") { openRecalledMenuId = nil; s.removeTaskRecalled(rec, taskId: item.id) }.buttonStyle(Pill()).fixedSize()
                                }.padding(.top, 2)
                            }
                        }.padding(.horizontal, 10).padding(.vertical, 8).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        .contextMenu { Button(rec.kind == "memory" ? "Forget" : "Remove") { s.removeTaskRecalled(rec, taskId: item.id) }; Button("Edit") { s.openHiveTarget(editTarget) } }
                    }
                }
            }
        }
    }

    private func outcomeStepsSection(_ stepRows: [(step: TaskLogStep, sub: SubagentItem?)], primarySubNames: Set<String>) -> some View {
        let distinctSubCount = Set(stepRows.compactMap { $0.sub == nil && $0.step.source == "subagent" ? $0.step.subagentName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() : nil }.filter { !$0.isEmpty }).count
        return VStack(alignment: .leading, spacing: 8) {
            Button { showSteps.toggle() } label: {
                HStack(spacing: 5) {
                    Text("Activity & logs").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                    Text("\(stepRows.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize()
                    Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(showSteps ? 180 : 0))
                    Spacer()
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if showSteps {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(stepRows.enumerated()), id: \.element.step.id) { idx, row in
                        let st = row.step, sub = row.sub, parsed = ChatEntry.fromStepRow(id: st.id, who: st.who, text: st.text)?.entry
                        let label = sub.map { "Subagent: \($0.name)\($0.liveLine.isEmpty ? "" : " — \($0.liveLine)")" } ?? ((parsed?.text.isEmpty == false) ? parsed!.text : st.text)
                        let stepFile: String = {
                            guard sub == nil else { return "" }
                            let cand = !st.filePath.isEmpty ? st.filePath : ((parsed?.stepKind == "edit" || parsed?.stepKind == "read") ? (parsed?.stepInput.split(separator: "\n", maxSplits: 1).first.map(String.init)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "") : "")
                            return (!cand.isEmpty && FileViewerTarget.parse(cand, baseDir: taskBaseDir, projectSlug: taskProjectSlug) != nil) ? cand : ""
                        }()
                        let stepDiff = !st.diff.isEmpty ? st.diff : (parsed?.stepDiff ?? ""), stepAdded = st.added > 0 ? st.added : (parsed?.stepAdded ?? 0), stepRemoved = st.removed > 0 ? st.removed : (parsed?.stepRemoved ?? 0)
                        let isEditStep = st.who == "files" || st.who == "edit" || !stepDiff.isEmpty || parsed?.stepKind == "edit"
                        let hasDetail = sub != nil || (parsed?.stepInput.isEmpty == false) || (parsed?.stepOutput.isEmpty == false), isExp = expandedStepIds.contains(st.id)
                        let subLabel = TaskStepDisplayHelpers.visibleSubagentLabel(at: idx, in: stepRows, primarySubNames: primarySubNames, distinctSubCount: distinctSubCount)
                        VStack(alignment: .leading, spacing: 5) {
                            Button {
                                if let sub { _ = s.openSubagentTab(subId: sub.id, title: sub.name, taskId: item.id, projectSlug: taskProjectSlug ?? ""); return }
                                if !stepFile.isEmpty { _ = s.openFileTab(path: stepFile, projectSlug: taskProjectSlug, baseDir: taskBaseDir, inlineDiff: stepDiff.isEmpty ? nil : stepDiff, preferDiff: isEditStep); return }
                                guard hasDetail else { return }
                                if isExp { expandedStepIds.remove(st.id) } else { expandedStepIds.insert(st.id) }
                            } label: {
                                HStack(alignment: .center, spacing: 8) {
                                    if !stepFile.isEmpty { FileStepLabel(label: label, filePath: stepFile, font: mono(12), iconSize: 13).frame(maxWidth: .infinity, alignment: .leading) }
                                    else {
                                        if sub?.isWorking == true { Spinner() }
                                        Text(label).font(mono(12)).foregroundStyle(Ink.muted).lineLimit(isExp ? nil : 2).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                    if !subLabel.isEmpty { Text(subLabel).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).frame(maxWidth: 160, alignment: .trailing) }
                                    if let sub, sub.isWorking || sub.status == "error" { Tag(text: sub.isWorking ? "Working" : "Error", color: sub.isWorking ? Ink.honey : Ink.alert, fill: sub.isWorking ? Ink.honeyBg : Ink.alertBg).fixedSize() }
                                    if stepAdded > 0 { Text("+\(stepAdded)").font(mono(12)).foregroundStyle(Ink.good).fixedSize() }
                                    if stepRemoved > 0 { Text("-\(stepRemoved)").font(mono(12)).foregroundStyle(Ink.alert).fixedSize() }
                                    if st.at > 0 { Text(IdeStore.ago(s.now, st.at)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
                                }.contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor()
                            if isExp, let p = parsed {
                                VStack(alignment: .leading, spacing: 6) {
                                    if !p.stepInput.isEmpty { Text(p.stepInput).font(mono(12)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                                    if !p.stepOutput.isEmpty { Text(TraceCraftHelpers.renderAnsiTerminalOutput(p.stepOutput, projectSlug: taskProjectSlug, baseDir: taskBaseDir)).font(mono(12)).foregroundStyle(Ink.faint).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).environment(\.openURL, OpenURLAction { url in s.openHiveTarget(url.absoluteString, projectSlug: taskProjectSlug, baseDir: taskBaseDir); return .handled }) }
                                }.padding(.leading, 12)
                            }
                        }.padding(.vertical, 4)
                    }
                }
            }
        }
    }
}
