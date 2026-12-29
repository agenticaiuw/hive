import Foundation
import SwiftUI

struct InlineDiffRow: Identifiable, Equatable {
    enum Kind: Equatable { case context, added, removed }
    let id: Int, kind: Kind, oldLine: Int?, newLine: Int?, text: String
}

/// Cursor-style full-file + inline-diff merger: combines full source lines with a unified diff
/// (working tree vs HEAD, staged, untracked, or HEAD~1..HEAD) into one continuous view.
enum UnifiedInlineDiff {
    struct Result: Equatable { let rows: [InlineDiffRow]; let added: Int; let removed: Int; let changeRowIds: [Int] }
    private struct HunkLine { enum Op { case context, add, del }; let op: Op; let text: String }
    private struct Hunk { let oldStart: Int; let newStart: Int; let lines: [HunkLine] }
    private static let hunkHeaderRegex = try? NSRegularExpression(pattern: #"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@"#)

    static func extractSection(from rawDiff: String, fileName: String, path: String) -> String {
        let trimmed = rawDiff.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let sections = DiffParser.split(trimmed)
        if sections.count <= 1 { return trimmed }
        let normPath = path.replacingOccurrences(of: "\\", with: "/").lowercased(), normName = fileName.lowercased()
        if let exact = sections.first(where: {
            let sp = $0.path.replacingOccurrences(of: "\\", with: "/").lowercased()
            return sp == normPath || normPath.hasSuffix("/" + sp) || sp.hasSuffix("/" + normPath)
        }) { return exact.rawSlice }
        if !normName.isEmpty, let byName = sections.first(where: { ($0.path as NSString).lastPathComponent.lowercased() == normName }) {
            return byName.rawSlice
        }
        return sections.first?.rawSlice ?? trimmed
    }

    private static func parseHunks(from diffSection: String) -> [Hunk] {
        let lines = diffSection.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var hunks: [Hunk] = [], curOld = 0, curNew = 0, curLines: [HunkLine] = [], inHunk = false
        func flush() { if inHunk && !curLines.isEmpty { hunks.append(Hunk(oldStart: curOld, newStart: curNew, lines: curLines)) }; curLines = [] }
        for raw in lines {
            if let re = hunkHeaderRegex {
                let ns = raw as NSString
                if let m = re.firstMatch(in: raw, range: NSRange(location: 0, length: ns.length)),
                   m.range(at: 1).location != NSNotFound, m.range(at: 2).location != NSNotFound {
                    flush()
                    curOld = Int(ns.substring(with: m.range(at: 1))) ?? 1
                    curNew = Int(ns.substring(with: m.range(at: 2))) ?? 1
                    inHunk = true; continue
                }
            }
            if !inHunk { continue }
            if raw.hasPrefix("diff --git ") { flush(); inHunk = false; continue }
            if raw.hasPrefix("\\ No newline") { continue }
            if raw.hasPrefix("+") { curLines.append(HunkLine(op: .add, text: String(raw.dropFirst()))) }
            else if raw.hasPrefix("-") { curLines.append(HunkLine(op: .del, text: String(raw.dropFirst()))) }
            else if raw.hasPrefix(" ") { curLines.append(HunkLine(op: .context, text: String(raw.dropFirst()))) }
            else if raw.isEmpty { curLines.append(HunkLine(op: .context, text: "")) }
        }
        flush()
        return hunks.sorted { ($0.newStart, $0.oldStart) < ($1.newStart, $1.oldStart) }
    }

    static func buildRows(fullContent: String, unifiedDiff: String, fileName: String = "", path: String = "") -> Result {
        let normContent = fullContent.replacingOccurrences(of: "\r\n", with: "\n")
        let hasContent = !normContent.isEmpty
        var fileLines = hasContent ? normContent.components(separatedBy: "\n") : []
        if fileLines.count > 1 && fileLines.last == "" && normContent.hasSuffix("\n") { fileLines.removeLast() }
        let section = extractSection(from: unifiedDiff, fileName: fileName, path: path)
        let hunks = section.isEmpty ? [] : parseHunks(from: section)
        var rows: [InlineDiffRow] = [], added = 0, removed = 0, nextId = 1
        func appendRow(_ kind: InlineDiffRow.Kind, oldLine: Int?, newLine: Int?, text: String) {
            rows.append(InlineDiffRow(id: nextId, kind: kind, oldLine: oldLine, newLine: newLine, text: text))
            nextId += 1; if kind == .added { added += 1 } else if kind == .removed { removed += 1 }
        }
        if hunks.isEmpty {
            for (idx, line) in fileLines.enumerated() { appendRow(.context, oldLine: idx + 1, newLine: idx + 1, text: line) }
            return Result(rows: rows, added: 0, removed: 0, changeRowIds: [])
        }
        if !hasContent {
            for h in hunks {
                var o = max(1, h.oldStart), n = max(1, h.newStart)
                for hl in h.lines {
                    switch hl.op {
                    case .context: appendRow(.context, oldLine: o, newLine: n, text: hl.text); o += 1; n += 1
                    case .del: appendRow(.removed, oldLine: o, newLine: nil, text: hl.text); o += 1
                    case .add: appendRow(.added, oldLine: nil, newLine: n, text: hl.text); n += 1
                    }
                }
            }
        } else {
            var newCursor = 1, oldDelta = 0
            for h in hunks {
                let targetNew = h.newStart == 0 ? 1 : max(newCursor, min(h.newStart, fileLines.count + 1))
                while newCursor < targetNew && newCursor <= fileLines.count {
                    appendRow(.context, oldLine: max(1, newCursor - oldDelta), newLine: newCursor, text: fileLines[newCursor - 1])
                    newCursor += 1
                }
                var o = max(1, h.oldStart)
                for hl in h.lines {
                    switch hl.op {
                    case .del: appendRow(.removed, oldLine: o, newLine: nil, text: hl.text); o += 1; oldDelta -= 1
                    case .add:
                        let txt = newCursor <= fileLines.count ? fileLines[newCursor - 1] : hl.text
                        appendRow(.added, oldLine: nil, newLine: newCursor, text: txt); newCursor += 1; oldDelta += 1
                    case .context:
                        if newCursor <= fileLines.count { appendRow(.context, oldLine: o, newLine: newCursor, text: fileLines[newCursor - 1]); newCursor += 1 }
                        else { appendRow(.context, oldLine: o, newLine: nil, text: hl.text) }
                        o += 1
                    }
                }
            }
            while newCursor <= fileLines.count {
                appendRow(.context, oldLine: max(1, newCursor - oldDelta), newLine: newCursor, text: fileLines[newCursor - 1])
                newCursor += 1
            }
        }
        var changeIds: [Int] = [], prevChanged = false
        for r in rows { let c = r.kind != .context; if c && !prevChanged { changeIds.append(r.id) }; prevChanged = c }
        return Result(rows: rows, added: added, removed: removed, changeRowIds: changeIds)
    }
}

struct UnifiedInlineDiffLinesView: View {
    let result: UnifiedInlineDiff.Result, path: String, query: String
    var ext: String = "", highlightRange: ClosedRange<Int>? = nil, jumpTrigger = 0
    var activeChangeIndex = 0, changeJumpTrigger = 0, autoJumpToFirstChange = false
    let onQuote: (String) -> Void
    @State private var hoveredRowId: Int? = nil
    @State private var didInitialAutoJump = false

    private func scrollToHighlighted(_ proxy: ScrollViewProxy) {
        if let range = highlightRange, let hit = result.rows.first(where: { $0.newLine.map { range.contains($0) } == true }) {
            DispatchQueue.main.async { withAnimation(.easeOut(duration: 0.16)) { proxy.scrollTo(hit.id, anchor: .center) } }; return
        }
        if autoJumpToFirstChange, !didInitialAutoJump, let firstChg = result.changeRowIds.first {
            didInitialAutoJump = true
            DispatchQueue.main.async { withAnimation(.easeOut(duration: 0.16)) { proxy.scrollTo(firstChg, anchor: .center) } }
        }
    }

    private func scrollToChange(_ proxy: ScrollViewProxy) {
        guard !result.changeRowIds.isEmpty else { return }
        let idx = ((activeChangeIndex % result.changeRowIds.count) + result.changeRowIds.count) % result.changeRowIds.count
        DispatchQueue.main.async { withAnimation(.easeOut(duration: 0.16)) { proxy.scrollTo(result.changeRowIds[idx], anchor: .center) } }
    }

    var body: some View {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let hasDiff = result.added > 0 || result.removed > 0
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(result.rows) { row in
                        let lineNum = row.newLine ?? row.oldLine
                        let anchored = row.newLine.map { highlightRange?.contains($0) == true } ?? false
                        let matched = !q.isEmpty && row.text.lowercased().contains(q), isHover = hoveredRowId == row.id
                        let rowBg: Color = anchored ? Ink.honeyBg : (matched ? Ink.honeyBg.opacity(0.6) : (row.kind == .added ? Ink.good.opacity(0.13) : (row.kind == .removed ? Ink.alert.opacity(0.13) : (isHover ? Ink.hover : Color.clear))))
                        let barCol: Color = row.kind == .added ? Ink.good : (row.kind == .removed ? Ink.alert : Color.clear)
                        HStack(alignment: .top, spacing: 0) {
                            Rectangle().fill(barCol).frame(width: 2)
                            HStack(alignment: .top, spacing: 8) {
                                Text(lineNum.map(String.init) ?? "").font(mono(11).monospacedDigit())
                                    .foregroundStyle((anchored || matched) ? Ink.honey : (row.kind == .removed ? Ink.alert.opacity(0.75) : Ink.faint)).frame(width: 38, alignment: .trailing)
                                if hasDiff {
                                    Text(row.kind == .added ? "+" : (row.kind == .removed ? "-" : " ")).font(mono(11.5))
                                        .foregroundStyle(row.kind == .added ? Ink.good : (row.kind == .removed ? Ink.alert : Ink.faint)).frame(width: 10, alignment: .center)
                                }
                                Text(SyntaxHighlighter.highlightLine(row.text, ext: ext)).font(mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                                if isHover {
                                    Button("Quote") {
                                        let ref = lineNum.map { "\(path):\($0)" } ?? path
                                        onQuote("> `\(ref)` \(row.text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(140))")
                                    }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey)
                                        .padding(.horizontal, 6).frame(height: 18).background(Ink.card, in: RoundedRectangle(cornerRadius: 4)).overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Ink.line))
                                }
                            }.padding(.leading, 8).padding(.trailing, 12).padding(.vertical, 2)
                        }
                        .background(rowBg).id(row.id)
                        .onHover { on in hoveredRowId = on ? row.id : (hoveredRowId == row.id ? nil : hoveredRowId) }
                    }
                }.padding(.vertical, 10)
            }
            .onAppear { scrollToHighlighted(proxy) }
            .onChange(of: highlightRange) { _, _ in scrollToHighlighted(proxy) }
            .onChange(of: jumpTrigger) { _, _ in scrollToHighlighted(proxy) }
            .onChange(of: result.changeRowIds.count) { _, _ in scrollToHighlighted(proxy) }
            .onChange(of: changeJumpTrigger) { _, _ in scrollToChange(proxy) }
        }
    }
}
