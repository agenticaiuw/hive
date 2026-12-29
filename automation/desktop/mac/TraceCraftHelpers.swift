import Foundation
import SwiftUI

enum FuzzyFileMatcher {
    static func parseQuickOpenQuery(_ raw: String) -> (query: String, line: Int?) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return ("", nil) }
        if let hi = trimmed.lastIndex(of: "#"), let r = TraceCraftHelpers.parseLineAnchor("#\(trimmed[trimmed.index(after: hi)...])") { return (String(trimmed[..<hi]).trimmingCharacters(in: .whitespaces), r.lowerBound) }
        if let ci = trimmed.lastIndex(of: ":") {
            let tail = String(trimmed[trimmed.index(after: ci)...]).trimmingCharacters(in: .whitespaces)
            if !tail.isEmpty, tail.allSatisfy(\.isNumber), let ln = Int(tail), ln > 0 { return (String(trimmed[..<ci]).trimmingCharacters(in: .whitespaces), ln) }
        }
        return (trimmed, nil)
    }
    static func score(target: String, query: String) -> Int {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(); guard !q.isEmpty else { return 1 }
        let chars = Array(target), low = Array(target.lowercased()), qChars = Array(q)
        var qi = 0, total = 0, run = 0
        for i in low.indices {
            if qi < qChars.count && low[i] == qChars[qi] {
                let p = i > 0 ? chars[i - 1] : nil
                let b = i == 0 || p == "/" || p == "." || p == "_" || p == "-" || p == " " || (chars[i].isUppercase && (p?.isLowercase ?? false))
                run += 1; total += 10 + (b ? 14 : 0) + (run > 1 ? run * 6 : 0); qi += 1
            } else { run = 0 }
        }
        return qi == qChars.count ? total : -1
    }
    static func filter(projectFiles: [ProjectFileEntry], mentioned: [ProjectFileEntry] = [], query: String, limit: Int = 14, includeNonRepoMentioned: Bool = false) -> [ProjectFileEntry] {
        var combined: [ProjectFileEntry] = [], seen: Set<String> = []
        for f in mentioned where (includeNonRepoMentioned || !ProjectFileTreeBuilder.isNonRepoPath(f.path)) && seen.insert(f.id).inserted { combined.append(f) }
        for f in projectFiles where !ProjectFileTreeBuilder.isNonRepoPath(f.path) && seen.insert(f.id).inserted { combined.append(f) }
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return Array(combined.prefix(limit)) }
        return combined.compactMap { e -> (Int, ProjectFileEntry)? in
            let ps = score(target: e.path, query: q), ns = score(target: e.name, query: q); guard ps >= 0 || ns >= 0 else { return nil }
            let nl = e.name.lowercased(), pl = e.path.lowercased()
            let bonus = (nl == q ? 1000 : (nl.hasPrefix(q) ? 500 : (nl.contains(q) ? 300 : (pl.contains(q) ? 160 : 0)))) + (ns > 0 ? ns + 80 : 0) + (e.isMentioned ? 40 : 0)
            return (max(ps, ns) + bonus, e)
        }.sorted { $0.0 != $1.0 ? $0.0 > $1.0 : ($0.1.path.count != $1.1.path.count ? $0.1.path.count < $1.1.path.count : $0.1.path.lowercased() < $1.1.path.lowercased()) }.prefix(limit).map(\.1)
    }
}

struct PromptTraceStepGroup: Identifiable, Equatable {
    let id, summary: String; let steps: [PromptTraceStep]; var isSingle: Bool { steps.count == 1 }
}

enum TraceCraftHelpers {
    private static let fileLineRe = try? NSRegularExpression(pattern: #"(?<![A-Za-z0-9_@:/])((?:\./|\.\./|~/|/)?(?:[A-Za-z0-9_.\-]+/)*[A-Za-z0-9_][A-Za-z0-9_.\-]*\.([A-Za-z]{1,10}))(?::(\d+)(?::(\d+))?|#L(\d+)(?:-L?\d+)?)(?![A-Za-z0-9_])"#)
    private static let noiseRes = [try? NSRegularExpression(pattern: #"\x1B\][^\x07\x1B]*(?:\x07|\x1B\\)"#), try? NSRegularExpression(pattern: #"\x1B(?:[()][A-Za-z0-9]|[@-Z\\^_])"#)].compactMap { $0 }
    private static let csiRe = try? NSRegularExpression(pattern: #"\x1B\[([0-9:;<=>?]*)([ -/]*)([@-~])"#)
    private static let sgrPalette: [Int: Color] = [
        30: Ink.faint, 90: Ink.faint, 31: Ink.alert, 91: Ink.alert, 32: Ink.good, 92: Ink.good, 33: Ink.honey, 93: Ink.honey, 34: Ink.link, 94: Ink.link,
        35: Color(.sRGB, red: 0.76, green: 0.66, blue: 0.94), 95: Color(.sRGB, red: 0.76, green: 0.66, blue: 0.94),
        36: Color(.sRGB, red: 0.52, green: 0.80, blue: 0.88), 96: Color(.sRGB, red: 0.52, green: 0.80, blue: 0.88), 37: Ink.text, 97: Ink.text,
    ]
    static func parseLineAnchor(_ anchor: String?) -> ClosedRange<Int>? {
        guard var raw = anchor?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
        if raw.hasPrefix("#") || raw.hasPrefix(":") { raw.removeFirst() }
        let parts = raw.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false)
        func num(_ s: Substring, allowCol: Bool) -> Int? {
            var t = s.trimmingCharacters(in: .whitespaces); if t.hasPrefix("L") || t.hasPrefix("l") { t.removeFirst() }
            if allowCol, let c = t.firstIndex(of: ":") { t = String(t[..<c]) }
            guard !t.isEmpty, t.allSatisfy(\.isNumber), let n = Int(t), n > 0 else { return nil }; return n
        }
        guard let lo = num(parts[0], allowCol: parts.count == 1) else { return nil }
        if parts.count == 1 { return lo...lo }
        guard let hi = num(parts[1], allowCol: false) else { return nil }
        return min(lo, hi)...max(lo, hi)
    }
    static func formatThoughtSummary(durationMs: Int64, live: Bool, defaultLabel: String = "Thought") -> String {
        guard durationMs > 0 else { return live ? "Thinking…" : defaultLabel }
        let s = max(1, Int((durationMs + 500) / 1000)), dur = s < 60 ? "\(s)s" : (s % 60 == 0 ? "\(s / 60)m" : "\(s / 60)m \(s % 60)s")
        return live ? "Thinking… \(dur)" : "Thought for \(dur)"
    }
    static func thoughtDurationMs(for entries: [ChatEntry], nextAt: Int64? = nil) -> Int64 {
        guard let firstAt = entries.first?.at, firstAt > 0 else { return 0 }
        var best = max(Int64(0), (entries.last?.at ?? firstAt) - firstAt)
        if let nAt = nextAt, nAt > firstAt, nAt - firstAt < 3_600_000 { best = max(best, nAt - firstAt) }
        return best
    }
    private enum StepCat: Hashable { case read, search, edit, cmd, browser, other }
    private static func classify(_ kRaw: String, _ tRaw: String) -> StepCat {
        let k = kRaw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), t = tRaw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if k == "search" || t.hasPrefix("searched ") || t.hasPrefix("web search") || t.hasPrefix("search ") || t.hasPrefix("grep ") { return .search }
        if k == "edit" || t.hasPrefix("edit ") || t.hasPrefix("edited ") || t.hasPrefix("write ") || t.hasPrefix("wrote ") || t.hasPrefix("created ") || t.hasPrefix("patched ") { return .edit }
        if k == "read" || t.hasPrefix("read ") || t.hasPrefix("viewed ") || t.hasPrefix("analyzed ") || t.hasPrefix("listed ") { return .read }
        if k == "cmd" || t.hasPrefix("exec ") || t.hasPrefix("$ ") || t.hasPrefix("ran ") { return .cmd }
        return (k == "browser" || t.hasPrefix("browsed ")) ? .browser : .other
    }
    private static func phrase(_ cat: StepCat, count: Int, files: Int, add: Int, rem: Int) -> String {
        switch cat {
        case .read: return "Analyzed \(files) \(files == 1 ? "file" : "files")"
        case .search: return "Searched \(count) \(count == 1 ? "query" : "queries")"
        case .edit:
            let d = add > 0 && rem > 0 ? " (+\(add) -\(rem))" : (add > 0 ? " (+\(add))" : (rem > 0 ? " (-\(rem))" : ""))
            return "Edited \(files) \(files == 1 ? "file" : "files")\(d)"
        case .cmd: return "Ran \(count) \(count == 1 ? "command" : "commands")"
        case .browser: return "Browsed \(count) \(count == 1 ? "page" : "pages")"
        case .other: return "\(count) \(count == 1 ? "step" : "steps")"
        }
    }
    static func summarizeStepGroup(_ steps: [ChatEntry]) -> String {
        guard !steps.isEmpty else { return "0 steps" }
        var buckets: [StepCat: [ChatEntry]] = [:]; for s in steps { buckets[classify(s.stepKind, s.text), default: []].append(s) }
        let ordered: [StepCat] = [.read, .search, .edit, .cmd, .browser, .other].filter { buckets[$0] != nil }
        guard ordered.count <= 2, !(buckets[.other] != nil && buckets.count > 1) else { return "\(steps.count) \(steps.count == 1 ? "step" : "steps")" }
        let ps = ordered.map { cat -> String in
            let list = buckets[cat] ?? []; var seen: Set<String> = [], anon = 0
            for s in list { let ps = s.stepInput.components(separatedBy: "\n").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }; if ps.isEmpty { anon += 1 } else { ps.forEach { seen.insert($0.lowercased()) } } }
            return phrase(cat, count: list.count, files: max(1, seen.count + anon), add: list.reduce(0) { $0 + max(0, $1.stepAdded) }, rem: list.reduce(0) { $0 + max(0, $1.stepRemoved) })
        }
        return ps.count == 1 ? ps[0] : "\(ps[0]), \(ps[1].prefix(1).lowercased())\(ps[1].dropFirst())"
    }
    static func summarizePromptSteps(_ steps: [PromptTraceStep]) -> String {
        guard !steps.isEmpty else { return "0 steps" }
        let cats = Set(steps.map { classify($0.kind, $0.label) })
        guard cats.count == 1, let cat = cats.first, cat != .other else { return "\(steps.count) \(steps.count == 1 ? "step" : "steps")" }
        var seen: Set<String> = [], anon = 0
        for s in steps { let p = s.filePath.trimmingCharacters(in: .whitespacesAndNewlines); if p.isEmpty { anon += 1 } else { seen.insert(p.lowercased()) } }
        return phrase(cat, count: steps.count, files: max(1, seen.count + anon), add: steps.reduce(0) { $0 + max(0, $1.added) }, rem: steps.reduce(0) { $0 + max(0, $1.removed) })
    }
    static func groupPromptSteps(_ steps: [PromptTraceStep]) -> [PromptTraceStepGroup] {
        var out: [PromptTraceStepGroup] = [], curCat: StepCat? = nil, curList: [PromptTraceStep] = []
        func flush() { guard let f = curList.first else { return }; out.append(.init(id: "grp:\(f.id):\(curList.count)", summary: curList.count > 1 ? summarizePromptSteps(curList) : f.label, steps: curList)); curList.removeAll() }
        for st in steps {
            let cat = classify(st.kind, st.label)
            if cat != .other && cat == curCat && !st.isRunning && !st.isFailed && !(curList.last?.isRunning ?? false) && !(curList.last?.isFailed ?? false) { curList.append(st) }
            else { flush(); curCat = cat; curList = [st] }
        }
        flush(); return out
    }
    static func stepFilePath(for step: ChatEntry) -> String? {
        guard step.stepKind == "edit" || step.stepKind == "read", let first = step.stepInput.split(separator: "\n", maxSplits: 1).first else { return nil }
        let clean = first.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, !clean.contains("://"), clean.count <= 320 else { return nil }
        let ext = ((clean as NSString).lastPathComponent as NSString).pathExtension.lowercased()
        return (clean.hasPrefix("/") || clean.hasPrefix("~") || clean.contains("/") || FileMentionLinker.isValidExtension(ext)) ? clean : nil
    }
    static func fileLineLinkURL(path: String, line: Int, projectSlug: String? = nil, baseDir: String? = nil) -> URL? {
        var clean = path.trimmingCharacters(in: .whitespacesAndNewlines); if clean.hasPrefix("./") && clean.count > 2 { clean = String(clean.dropFirst(2)) }
        guard !clean.isEmpty, line > 0 else { return nil }
        var comps = URLComponents(); comps.scheme = "hive"; comps.host = "file"
        var items = [URLQueryItem(name: "path", value: clean)]
        if let s = projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty { items.append(URLQueryItem(name: "project", value: s)) }
        if let d = baseDir?.trimmingCharacters(in: .whitespacesAndNewlines), !d.isEmpty { items.append(URLQueryItem(name: "base_dir", value: d)) }
        comps.queryItems = items; comps.fragment = "L\(line)"; return comps.url
    }
    static func renderAnsiTerminalOutput(_ raw: String, projectSlug: String? = nil, baseDir: String? = nil) -> AttributedString {
        var cleaned = raw.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "")
        for re in noiseRes { cleaned = re.stringByReplacingMatches(in: cleaned, range: NSRange(location: 0, length: (cleaned as NSString).length), withTemplate: "") }
        let ns = cleaned as NSString, matches = csiRe?.matches(in: cleaned, range: NSRange(location: 0, length: ns.length)) ?? []
        var out = AttributedString(), fg: Color? = nil, bold = false, dim = false, italic = false, underline = false, cursor = 0
        func emit(_ text: String) {
            guard !text.isEmpty else { return }; var p = AttributedString(text)
            if let fg { p.foregroundColor = dim ? fg.opacity(0.65) : fg } else if dim { p.foregroundColor = Ink.faint }
            if bold || italic { var f = Font.system(size: 11.5, weight: bold ? .semibold : .regular, design: .monospaced); if italic { f = f.italic() }; p.font = f }
            if underline { p.underlineStyle = .single }; out.append(p)
        }
        for m in matches {
            if m.range.location > cursor { emit(ns.substring(with: NSRange(location: cursor, length: m.range.location - cursor))) }
            cursor = m.range.location + m.range.length; guard ns.substring(with: m.range(at: 3)) == "m" else { continue }
            let param = ns.substring(with: m.range(at: 1)), codes = param.isEmpty ? [0] : param.split(separator: ";", omittingEmptySubsequences: false).map { Int($0) ?? 0 }
            var i = 0
            while i < codes.count {
                switch codes[i] {
                case 0: fg = nil; bold = false; dim = false; italic = false; underline = false
                case 1: bold = true; case 2: dim = true; case 3: italic = true; case 4: underline = true
                case 22: bold = false; dim = false; case 23: italic = false; case 24: underline = false; case 39: fg = nil
                case 38, 48: i += (i + 1 < codes.count && codes[i + 1] == 5) ? 2 : ((i + 1 < codes.count && codes[i + 1] == 2) ? 4 : 0)
                case let c: if let col = sgrPalette[c] { fg = col }
                }; i += 1
            }
        }
        if cursor < ns.length { emit(ns.substring(from: cursor)) }
        let plain = String(out.characters)
        if let re = fileLineRe, !plain.isEmpty {
            let pns = plain as NSString
            for m in re.matches(in: plain, range: NSRange(location: 0, length: pns.length)) {
                let path = pns.substring(with: m.range(at: 1)), ext = pns.substring(with: m.range(at: 2)).lowercased()
                let lineStr = m.range(at: 3).location != NSNotFound ? pns.substring(with: m.range(at: 3)) : (m.range(at: 5).location != NSNotFound ? pns.substring(with: m.range(at: 5)) : "")
                guard FileMentionLinker.isValidExtension(ext), let line = Int(lineStr), line > 0 else { continue }
                var tokStart = m.range.location; while tokStart > 0 && ![32, 9, 10, 40, 91, 34, 39].contains(Int(pns.character(at: tokStart - 1))) { tokStart -= 1 }
                let pre = pns.substring(with: NSRange(location: tokStart, length: m.range.location - tokStart)).lowercased()
                if pre.contains("://") || pre.contains("@") || pre.contains("mailto:") { continue }
                guard let url = fileLineLinkURL(path: path, line: line, projectSlug: projectSlug, baseDir: baseDir), let sr = Range(m.range, in: plain),
                      let lo = AttributedString.Index(sr.lowerBound, within: out), let hi = AttributedString.Index(sr.upperBound, within: out) else { continue }
                out[lo..<hi].link = url; out[lo..<hi].foregroundColor = Ink.link; out[lo..<hi].underlineStyle = .single
            }
        }
        return out
    }
}

struct ThinkingGroupView: View {
    let entries: [ChatEntry]; let durationMs: Int64; var live = false; @Binding var open: Bool
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { open.toggle() } label: {
                HStack(spacing: 5) {
                    Text(TraceCraftHelpers.formatThoughtSummary(durationMs: durationMs, live: live)).font(Ink.metaFont(.medium).monospacedDigit())
                    Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).rotationEffect(.degrees(open ? 180 : 0))
                    Spacer(minLength: 0)
                }.foregroundStyle(Ink.faint).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor().accessibilityValue(open ? "Expanded" : "Collapsed")
            if open {
                VStack(alignment: .leading, spacing: 6) { ForEach(entries) { Text($0.text).font(inter(13).italic()).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled) } }
                    .padding(.leading, 10).overlay(alignment: .leading) { RoundedRectangle(cornerRadius: 1).fill(Ink.line).frame(width: 2) }
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}
