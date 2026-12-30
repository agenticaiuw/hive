import AppKit; import Foundation; import SwiftUI

struct InlineDiffRow: Identifiable, Equatable { enum Kind: Equatable { case context, added, removed }; let id: Int, kind: Kind, oldLine: Int?, newLine: Int?, text: String }
struct InlineDiffHunk: Identifiable, Equatable { let id: Int, firstRowId: Int, lastRowId: Int, startRowIndex: Int, endRowIndex: Int, lineNumber: Int, added: Int, removed: Int, preview: String, rowIds: Set<Int> }

/// Cursor-style full-file + inline-diff merger: combines full source lines with a unified diff
/// (working tree vs HEAD, staged, untracked, or HEAD~1..HEAD) into one continuous view.
enum UnifiedInlineDiff {
    struct Result: Equatable {
        let rows: [InlineDiffRow], added: Int, removed: Int, changeRowIds: [Int], hunks: [InlineDiffHunk], hunkByRowId: [Int: Int]
        init(rows: [InlineDiffRow], added: Int, removed: Int, changeRowIds: [Int], hunks: [InlineDiffHunk] = [], hunkByRowId: [Int: Int] = [:]) { self.rows = rows; self.added = added; self.removed = removed; self.changeRowIds = changeRowIds; self.hunks = hunks; self.hunkByRowId = hunkByRowId }
    }
    private struct HunkLine { enum Op { case context, add, del }; let op: Op; let text: String }
    private struct Hunk { let oldStart: Int; let newStart: Int; let lines: [HunkLine] }
    private static let hunkHeaderRegex = try? NSRegularExpression(pattern: #"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@"#)
    static func normalizedHunkIndex(_ raw: Int, count: Int) -> Int { count > 0 ? ((raw % count) + count) % count : 0 }
    static func nearestHunkIndex(forFraction fraction: Double, hunks: [InlineDiffHunk], totalRows: Int) -> Int? {
        guard !hunks.isEmpty else { return nil }; let c = min(1.0, max(0.0, fraction)), d = Double(max(1, totalRows))
        return hunks.enumerated().min { abs((Double($0.element.startRowIndex + $0.element.endRowIndex) * 0.5 + 0.5) / d - c) < abs((Double($1.element.startRowIndex + $1.element.endRowIndex) * 0.5 + 0.5) / d - c) }?.offset
    }
    static func formatLineQuote(path: String, row: InlineDiffRow) -> String { "> `\((row.newLine ?? row.oldLine).map { "\(path):\($0)" } ?? path)` \(row.text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(140))" }
    static func formatHunkQuote(path: String, hunk: InlineDiffHunk, rows: [InlineDiffRow]) -> String {
        guard hunk.startRowIndex >= 0, hunk.endRowIndex < rows.count, hunk.startRowIndex <= hunk.endRowIndex else { return "> `\(path):\(hunk.lineNumber)` \(hunk.preview.prefix(140))" }
        let sl = rows[hunk.startRowIndex...hunk.endRowIndex], lns = sl.compactMap { $0.newLine ?? $0.oldLine }, lo = lns.min() ?? hunk.lineNumber, hi = lns.max() ?? lo
        var out = ["> `\(lo == hi ? "\(path):L\(lo)" : "\(path):L\(lo)-L\(hi)")`"] + sl.prefix(12).map { "> \($0.kind == .added ? "+" : ($0.kind == .removed ? "-" : " ")) \($0.text.prefix(140))" }
        if sl.count > 12 { out.append("> … (\(sl.count - 12) more lines)") }; return out.joined(separator: "\n")
    }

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
        var changeIds: [Int] = [], metaHunks: [InlineDiffHunk] = [], hunkByRowId: [Int: Int] = [:], i = 0
        while i < rows.count {
            guard rows[i].kind != .context else { i += 1; continue }
            let sIdx = i, hIdx = metaHunks.count; var hAdd = 0, hDel = 0, addP = "", delP = "", fNew: Int? = nil, fOld: Int? = nil, ids: Set<Int> = []
            while i < rows.count && rows[i].kind != .context {
                let r = rows[i], t = r.text.trimmingCharacters(in: .whitespacesAndNewlines); ids.insert(r.id); hunkByRowId[r.id] = hIdx
                if r.kind == .added { hAdd += 1; if fNew == nil { fNew = r.newLine }; if addP.isEmpty && !t.isEmpty { addP = String(t.prefix(96)) } }
                else { hDel += 1; if fOld == nil { fOld = r.oldLine }; if delP.isEmpty && !t.isEmpty { delP = String(t.prefix(96)) } }
                i += 1
            }
            changeIds.append(rows[sIdx].id)
            metaHunks.append(InlineDiffHunk(id: hIdx + 1, firstRowId: rows[sIdx].id, lastRowId: rows[i - 1].id, startRowIndex: sIdx, endRowIndex: i - 1, lineNumber: fNew ?? fOld ?? 1, added: hAdd, removed: hDel, preview: addP.isEmpty ? delP : addP, rowIds: ids))
        }
        return Result(rows: rows, added: added, removed: removed, changeRowIds: changeIds, hunks: metaHunks, hunkByRowId: hunkByRowId)
    }
}

struct DiffHunkNavBar: View {
    let hunks: [InlineDiffHunk]; @Binding var activeChangeIndex: Int; let onJumpToHunk: (Int) -> Void
    @State private var pickerOpen = false; @State private var hoveredHunkId: Int? = nil
    var body: some View {
        let count = hunks.count
        if count > 0 {
            let curIdx = UnifiedInlineDiff.normalizedHunkIndex(activeChangeIndex, count: count)
            HStack(spacing: 2) {
                Button { pickerOpen.toggle() } label: {
                    HStack(spacing: 3) { Text("\(curIdx + 1) / \(count)").font(mono(10.5).monospacedDigit()).foregroundStyle(pickerOpen ? Ink.text : Ink.muted); Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).foregroundStyle(Ink.faint) }
                        .padding(.horizontal, 6).frame(height: 22).background(pickerOpen ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 4)).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help("Jump to change").popover(isPresented: $pickerOpen, arrowEdge: .bottom) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 2) {
                            ForEach(Array(hunks.enumerated()), id: \.element.id) { idx, h in
                                let act = idx == curIdx, hov = hoveredHunkId == h.id
                                Button { activeChangeIndex = idx; pickerOpen = false; onJumpToHunk(idx) } label: {
                                    HStack(spacing: 7) {
                                        Text("L\(h.lineNumber)").font(mono(11).monospacedDigit()).foregroundStyle(act ? Ink.honey : Ink.muted).frame(minWidth: 38, alignment: .trailing)
                                        HStack(spacing: 4) { if h.added > 0 { Text("+\(h.added)").font(mono(10.5).monospacedDigit()).foregroundStyle(Ink.good) }; if h.removed > 0 { Text("-\(h.removed)").font(mono(10.5).monospacedDigit()).foregroundStyle(Ink.alert) } }.fixedSize()
                                        Text(h.preview.isEmpty ? "Changed lines" : h.preview).font(mono(11)).foregroundStyle(act ? Ink.text : Ink.muted).lineLimit(1).truncationMode(.tail); Spacer(minLength: 4)
                                    }.padding(.horizontal, 8).padding(.vertical, 5).background(act || hov ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor().onHover { on in hoveredHunkId = on ? h.id : (hoveredHunkId == h.id ? nil : hoveredHunkId) }
                            }
                        }
                    }.frame(width: 320).frame(maxHeight: 280).padding(6).background(Ink.card).preferredColorScheme(.dark)
                }
                Button { let n = UnifiedInlineDiff.normalizedHunkIndex(curIdx - 1, count: count); activeChangeIndex = n; onJumpToHunk(n) } label: { Image(systemName: "chevron.up").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 22, height: 22).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Previous change (⌥↑ or ⇧F7)")
                Button { let n = UnifiedInlineDiff.normalizedHunkIndex(curIdx + 1, count: count); activeChangeIndex = n; onJumpToHunk(n) } label: { Image(systemName: "chevron.down").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 22, height: 22).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().help("Next change (⌥↓ or F7)")
            }.padding(.horizontal, 3).background(Ink.bg, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
        }
    }
}

private struct DiffOverviewRulerView: View {
    let hunks: [InlineDiffHunk], totalRows: Int, activeHunkIndex: Int, onSelectHunk: (Int) -> Void
    var body: some View {
        GeometryReader { geo in
            let h = max(1, geo.size.height), d = CGFloat(max(1, totalRows))
            ZStack(alignment: .top) {
                Ink.side.opacity(0.55)
                ForEach(Array(hunks.enumerated()), id: \.element.id) { idx, hk in
                    let act = idx == activeHunkIndex, sy = (CGFloat(hk.startRowIndex) / d) * h, th = min(h, max(act ? 5 : 4, (CGFloat(hk.endRowIndex - hk.startRowIndex + 1) / d) * h)), y = min(max(0, sy), max(0, h - th)), op: Double = act ? 1.0 : 0.68
                    Group { if hk.added > 0 && hk.removed > 0 { VStack(spacing: 0) { Rectangle().fill(Ink.alert.opacity(op)); Rectangle().fill(Ink.good.opacity(op)) }.clipShape(RoundedRectangle(cornerRadius: 1.5)) } else { RoundedRectangle(cornerRadius: 1.5).fill((hk.added > 0 ? Ink.good : Ink.alert).opacity(op)) } }
                        .frame(width: act ? 8 : 5, height: th).position(x: geo.size.width * 0.5, y: y + th * 0.5)
                }
            }.contentShape(Rectangle()).gesture(DragGesture(minimumDistance: 0).onEnded { val in if let hit = UnifiedInlineDiff.nearestHunkIndex(forFraction: Double(val.location.y / h), hunks: hunks, totalRows: totalRows) { onSelectHunk(hit) } })
        }.frame(width: 12).handCursor().help("Jump to diff hunk")
    }
}

private struct InlineDiffInteractionMonitor: NSViewRepresentable {
    let path: String, hasHunks: Bool, onStepHunk: (Int) -> Void, onQuote: (String) -> Void
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> NSView { let v = NSView(frame: .zero); context.coordinator.attach(host: v, path: path, hasHunks: hasHunks, onStepHunk: onStepHunk, onQuote: onQuote); return v }
    func updateNSView(_ nsView: NSView, context: Context) { context.coordinator.attach(host: nsView, path: path, hasHunks: hasHunks, onStepHunk: onStepHunk, onQuote: onQuote) }
    static func dismantleNSView(_ nsView: NSView, coordinator: Coordinator) { coordinator.detach() }
    @MainActor final class Coordinator {
        private weak var hostView: NSView?; private var path = "", hasHunks = false, onStepHunk: ((Int) -> Void)?, onQuote: ((String) -> Void)?, keyMon: Any?, mouseMon: Any?
        func attach(host: NSView, path: String, hasHunks: Bool, onStepHunk: @escaping (Int) -> Void, onQuote: @escaping (String) -> Void) {
            self.hostView = host; self.path = path; self.hasHunks = hasHunks; self.onStepHunk = onStepHunk; self.onQuote = onQuote
            if keyMon == nil { keyMon = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] ev in guard let self else { return ev }; let code = ev.keyCode, ch = ev.charactersIgnoringModifiers?.lowercased(), mods = ev.modifierFlags.intersection([.command, .option, .control, .shift]); return MainActor.assumeIsolated { self.onKey(code: code, ch: ch, mods: mods) } ? nil : ev } }
            if mouseMon == nil { mouseMon = NSEvent.addLocalMonitorForEvents(matching: .leftMouseUp) { [weak self] ev in Task { @MainActor [weak self] in self?.refreshPill() }; return ev } }
        }
        func detach() { if let m = keyMon { NSEvent.removeMonitor(m); keyMon = nil }; if let m = mouseMon { NSEvent.removeMonitor(m); mouseMon = nil }; if let h = hostView { QuoteFloatingPanel.shared.hide(ifOwner: h) }; hostView = nil }
        private func activeWin() -> NSWindow? { guard let h = hostView, let w = h.window, w.isVisible, w.isKeyWindow, !h.isHiddenOrHasHiddenAncestor else { return nil }; return w }
        private func isEditing(_ w: NSWindow) -> Bool { ((w.firstResponder as? NSTextView)?.isEditable == true) || ((w.firstResponder as? NSTextField)?.isEditable == true) }
        private func selectionInfo(in w: NSWindow) -> (String, NSRect)? {
            guard let h = hostView, !(w.firstResponder is ReplyTextView), !isEditing(w), (ReplyTextView.active?.selectedSnippet.isEmpty ?? true) else { return nil }
            if let rv = w.firstResponder as? NSView, !rv.convert(rv.bounds, to: nil).intersects(h.convert(h.bounds, to: nil)) { return nil }
            var raw = "", scr = NSRect.zero
            if let tv = w.firstResponder as? NSTextView, !tv.isEditable { let r = tv.selectedRange(), ns = tv.string as NSString; guard r.length > 0, r.location >= 0, r.location + r.length <= ns.length else { return nil }; raw = ns.substring(with: r); scr = tv.firstRect(forCharacterRange: r, actualRange: nil) }
            else if let tic = w.firstResponder as? NSTextInputClient { let r = tic.selectedRange(); guard r.location != NSNotFound, r.length > 0 else { return nil }; raw = tic.attributedSubstring(forProposedRange: r, actualRange: nil)?.string ?? ""; scr = tic.firstRect(forCharacterRange: r, actualRange: nil) }
            else { return nil }
            let snip = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !snip.isEmpty else { return nil }
            var loc = h.convert(w.convertFromScreen(scr), from: nil)
            if loc.width < 4 || loc.height < 4 { let pt = h.convert(w.mouseLocationOutsideOfEventStream, from: nil); loc = NSRect(x: pt.x - 16, y: pt.y - 10, width: 32, height: 20) }
            return h.bounds.insetBy(dx: -24, dy: -24).intersects(loc) ? (snip, loc) : nil
        }
        private func emit(_ s: String) { let t = s.trimmingCharacters(in: .whitespacesAndNewlines); if !t.isEmpty { onQuote?("> `\(path)` \(t.prefix(240))") } }
        private func refreshPill() { guard let h = hostView, let w = activeWin() else { return }; guard let (snip, rect) = selectionInfo(in: w) else { QuoteFloatingPanel.shared.hide(ifOwner: h); return }; QuoteFloatingPanel.shared.show(for: h, rectInView: rect, snippet: snip) { [weak self] in self?.emit(snip) } }
        private func onKey(code: UInt16, ch: String?, mods: NSEvent.ModifierFlags) -> Bool {
            guard let w = activeWin() else { return false }
            if mods == [.command], ch == "e", let (snip, _) = selectionInfo(in: w) { emit(snip); if let h = hostView { QuoteFloatingPanel.shared.hide(ifOwner: h) }; return true }
            guard hasHunks else { return false }
            if code == 98 && (mods.isEmpty || mods == [.shift]) { onStepHunk?(mods.contains(.shift) ? -1 : 1); return true }
            if mods == [.option], !isEditing(w) { if code == 125 { onStepHunk?(1); return true }; if code == 126 { onStepHunk?(-1); return true } }
            return false
        }
    }
}

struct UnifiedInlineDiffLinesView: View {
    let result: UnifiedInlineDiff.Result, path: String, query: String
    var ext: String = "", highlightRange: ClosedRange<Int>? = nil, jumpTrigger = 0, activeChangeIndex = 0, changeJumpTrigger = 0, autoJumpToFirstChange = false, onSelectHunk: ((Int) -> Void)? = nil
    let onQuote: (String) -> Void
    @State private var hoveredRowId: Int? = nil; @State private var didInitialAutoJump = false; @State private var scrollGen = 0
    private var activeHunkIdx: Int { UnifiedInlineDiff.normalizedHunkIndex(activeChangeIndex, count: result.hunks.count) }
    private var activeHunkRowIds: Set<Int> { result.hunks.isEmpty ? [] : result.hunks[activeHunkIdx].rowIds }
    private var useEagerStack: Bool { result.rows.count <= 1_200 }
    private func scrollToRow(_ rowId: Int, proxy: ScrollViewProxy, animated: Bool) {
        scrollGen &+= 1; let gen = scrollGen
        DispatchQueue.main.async {
            guard gen == scrollGen else { return }
            if animated && useEagerStack { withAnimation(.easeOut(duration: 0.14)) { proxy.scrollTo(rowId, anchor: .center) } } else { proxy.scrollTo(rowId, anchor: .center) }
            if !useEagerStack { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { guard gen == scrollGen else { return }; proxy.scrollTo(rowId, anchor: .center) } }
        }
    }
    private func scrollToHighlighted(_ proxy: ScrollViewProxy) {
        if let range = highlightRange, let hit = result.rows.first(where: { $0.newLine.map { range.contains($0) } == true }) { scrollToRow(hit.id, proxy: proxy, animated: true); return }
        if autoJumpToFirstChange, !didInitialAutoJump, let firstChg = result.changeRowIds.first { didInitialAutoJump = true; scrollToRow(firstChg, proxy: proxy, animated: false) }
    }
    private func scrollToChange(_ proxy: ScrollViewProxy) { guard !result.changeRowIds.isEmpty else { return }; scrollToRow(result.changeRowIds[UnifiedInlineDiff.normalizedHunkIndex(activeChangeIndex, count: result.changeRowIds.count)], proxy: proxy, animated: true) }
    private func jumpToHunkIndex(_ idx: Int, proxy: ScrollViewProxy) { guard !result.hunks.isEmpty else { return }; let n = UnifiedInlineDiff.normalizedHunkIndex(idx, count: result.hunks.count); onSelectHunk?(n); scrollToRow(result.hunks[n].firstRowId, proxy: proxy, animated: true) }
    @ViewBuilder private func diffRowView(_ row: InlineDiffRow, q: String, hasDiff: Bool, activeIds: Set<Int>) -> some View {
        let lineNum = row.newLine ?? row.oldLine, anchored = row.newLine.map { highlightRange?.contains($0) == true } ?? false, matched = !q.isEmpty && row.text.lowercased().contains(q), isHover = hoveredRowId == row.id, isActive = activeIds.contains(row.id)
        let rowBg: Color = anchored ? Ink.honeyBg : (matched ? Ink.honeyBg.opacity(0.6) : (row.kind == .added ? Ink.good.opacity(isActive ? 0.24 : 0.12) : (row.kind == .removed ? Ink.alert.opacity(isActive ? 0.24 : 0.12) : (isHover ? Ink.hover : Color.clear))))
        let barCol: Color = row.kind == .added ? (isActive ? Ink.good : Ink.good.opacity(0.65)) : (row.kind == .removed ? (isActive ? Ink.alert : Ink.alert.opacity(0.65)) : Color.clear)
        let lnCol: Color = (anchored || matched) ? Ink.honey : (isActive ? Ink.text : (row.kind == .removed ? Ink.alert.opacity(0.75) : Ink.faint))
        HStack(alignment: .top, spacing: 0) {
            Rectangle().fill(barCol).frame(width: isActive ? 3 : 2)
            HStack(alignment: .top, spacing: 8) {
                Text(lineNum.map(String.init) ?? "").font(mono(11).monospacedDigit()).foregroundStyle(lnCol).frame(width: 38, alignment: .trailing)
                if hasDiff { Text(row.kind == .added ? "+" : (row.kind == .removed ? "-" : " ")).font(mono(11.5)).foregroundStyle(row.kind == .added ? Ink.good : (row.kind == .removed ? Ink.alert : Ink.faint)).frame(width: 10, alignment: .center) }
                Text(SyntaxHighlighter.highlightLine(row.text, ext: ext)).font(mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.padding(.leading, 8).padding(.trailing, 12).padding(.vertical, 2)
        }
        .background(rowBg).id(row.id).onHover { on in hoveredRowId = on ? row.id : (hoveredRowId == row.id ? nil : hoveredRowId) }
        .contextMenu {
            Button("Quote line") { onQuote(UnifiedInlineDiff.formatLineQuote(path: path, row: row)) }
            if let hi = result.hunkByRowId[row.id], hi < result.hunks.count { Button("Quote diff hunk") { onQuote(UnifiedInlineDiff.formatHunkQuote(path: path, hunk: result.hunks[hi], rows: result.rows)) } }
            Divider(); Button("Copy line") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(row.text, forType: .string) }
        }
    }
    var body: some View {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), hasDiff = result.added > 0 || result.removed > 0, activeIds = activeHunkRowIds, curIdx = activeHunkIdx
        ScrollViewReader { proxy in
            HStack(spacing: 0) {
                ScrollView {
                    Group {
                        if useEagerStack { VStack(alignment: .leading, spacing: 0) { ForEach(result.rows) { diffRowView($0, q: q, hasDiff: hasDiff, activeIds: activeIds) } } }
                        else { LazyVStack(alignment: .leading, spacing: 0) { ForEach(result.rows) { diffRowView($0, q: q, hasDiff: hasDiff, activeIds: activeIds) } } }
                    }.padding(.vertical, 10)
                }
                if !result.hunks.isEmpty { DiffOverviewRulerView(hunks: result.hunks, totalRows: result.rows.count, activeHunkIndex: curIdx, onSelectHunk: { jumpToHunkIndex($0, proxy: proxy) }) }
            }
            .background(InlineDiffInteractionMonitor(path: path, hasHunks: !result.hunks.isEmpty, onStepHunk: { jumpToHunkIndex(curIdx + $0, proxy: proxy) }, onQuote: onQuote).allowsHitTesting(false))
            .onAppear { scrollToHighlighted(proxy) }.onChange(of: path) { _, _ in didInitialAutoJump = false; scrollToHighlighted(proxy) }
            .onChange(of: highlightRange) { _, _ in scrollToHighlighted(proxy) }.onChange(of: jumpTrigger) { _, _ in scrollToHighlighted(proxy) }
            .onChange(of: result.changeRowIds.count) { _, _ in scrollToHighlighted(proxy) }.onChange(of: changeJumpTrigger) { _, _ in scrollToChange(proxy) }
        }
    }
}
