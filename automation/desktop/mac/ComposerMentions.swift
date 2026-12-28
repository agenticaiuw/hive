import AppKit
import Foundation
import SwiftUI

struct ComposerMentionQuery: Equatable {
    enum Kind: Equatable { case file, slash }
    let kind: Kind, query: String, rawToken: String, range: NSRange
}

struct ComposerSlashAction: Identifiable, Equatable {
    let id, command, subtitle, icon, promptPrefix: String; let enablePlanMode: Bool
    static let defaults: [ComposerSlashAction] = [
        .init(id: "plan", command: "/plan", subtitle: "Outline steps before making changes", icon: "list.bullet.rectangle", promptPrefix: "Outline a concise plan before making changes: ", enablePlanMode: true),
        .init(id: "verify", command: "/verify", subtitle: "Run relevant checks and tests", icon: "checkmark.shield", promptPrefix: "Verify the changes by running relevant checks and tests. ", enablePlanMode: false),
        .init(id: "review", command: "/review", subtitle: "Review for bugs and edge cases", icon: "eye", promptPrefix: "Review the recent changes carefully for bugs, edge cases, and regressions. ", enablePlanMode: false),
        .init(id: "handoff", command: "/handoff", subtitle: "Summarize status and next steps", icon: "arrow.right.circle", promptPrefix: "Summarize current status, key decisions, and next steps for handoff. ", enablePlanMode: false),
    ]
}

enum ComposerMentionParser {
    private static let boundaries: Set<UInt16> = [32, 9, 10, 13, 0xFFFC, 0xE000, 0xE001, 0xE002, 0xE003, 0xE004, 0xE005, 0xE006, 0xE007, 0xE008, 0xE009, 0xE00A, 0xE00B]

    static func detect(in text: String, caretUTF16: Int? = nil, hasProjectFolder: Bool) -> ComposerMentionQuery? {
        let ns = text as NSString, caret = min(max(0, caretUTF16 ?? ns.length), ns.length); guard caret > 0 else { return nil }
        var start = caret; while start > 0 && !boundaries.contains(ns.character(at: start - 1)) { start -= 1 }
        let len = caret - start; guard len > 0, len <= 80 else { return nil }
        let r = NSRange(location: start, length: len), tok = ns.substring(with: r)
        if tok.hasPrefix("@") { let q = String(tok.dropFirst()); return (hasProjectFolder && !q.contains("@")) ? ComposerMentionQuery(kind: .file, query: q, rawToken: tok, range: r) : nil }
        if tok.hasPrefix("/") { let q = String(tok.dropFirst()); return (!q.contains("/") && q.count <= 24) ? ComposerMentionQuery(kind: .slash, query: q, rawToken: tok, range: r) : nil }
        return nil
    }

    static func matchFiles(query: String, projectFiles: [ProjectFileEntry], mentionedPaths: [String], limit: Int = 8) -> [ProjectFileEntry] {
        var mentioned: [ProjectFileEntry] = [], seen: Set<String> = []
        for raw in mentionedPaths {
            var p = raw.trimmingCharacters(in: .whitespacesAndNewlines); if p.hasPrefix("./") && p.count > 2 { p = String(p.dropFirst(2)) }
            guard !p.isEmpty, !p.lowercased().hasPrefix("/api/files/"), !ProjectFileTreeBuilder.isNonRepoPath(p) else { continue }
            let e = ProjectFileEntry(path: p, isMentioned: true); if seen.insert(e.id).inserted { mentioned.append(e) }
        }
        return FuzzyFileMatcher.filter(projectFiles: projectFiles, mentioned: mentioned, query: query, limit: limit)
    }
    static func matchSlashActions(query: String) -> [ComposerSlashAction] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return q.isEmpty ? ComposerSlashAction.defaults : ComposerSlashAction.defaults.filter { $0.id.contains(q) || $0.subtitle.lowercased().contains(q) }
    }
}

extension ChatTextView {
    func activeMentionQuery(hasProjectFolder: Bool) -> ComposerMentionQuery? {
        guard !hasMarkedText(), selectedRange().length == 0, let raw = textStorage?.string else { return nil }
        return ComposerMentionParser.detect(in: raw, caretUTF16: selectedRange().location, hasProjectFolder: hasProjectFolder)
    }
    func replaceMentionRange(_ range: NSRange, insertText: String? = nil, filePath: String? = nil) {
        guard let ts = textStorage, range.location >= 0, range.location + range.length <= ts.length else { return }
        let rep = NSMutableAttributedString()
        if let filePath, !filePath.isEmpty { rep.append(Self.fileAttributed(filePath, isFolder: false, base: baseAttributes)); rep.append(NSAttributedString(string: " ", attributes: baseAttributes)) }
        else if let insertText { rep.append(NSAttributedString(string: insertText, attributes: baseAttributes)) }
        guard shouldChangeText(in: range, replacementString: nil) else { return }
        ts.replaceCharacters(in: range, with: rep); didChangeText(); typingAttributes = baseAttributes
        let next = NSRange(location: range.location + rep.length, length: 0); setSelectedRange(next); scrollRangeToVisible(next)
    }
}

@MainActor final class ComposerMentionController: ObservableObject {
    @Published var selectedIndex = 0; var activeCount = 0; var onAccept: (() -> Bool)? = nil; var onDismiss: (() -> Bool)? = nil
    func sync(count: Int, onAccept: (() -> Bool)?, onDismiss: (() -> Bool)?) { activeCount = count; self.onAccept = onAccept; self.onDismiss = onDismiss; if count == 0 { if selectedIndex != 0 { selectedIndex = 0 } } else if selectedIndex >= count { selectedIndex = 0 } }
    func handleKeyDown(_ ev: NSEvent) -> Bool {
        guard activeCount > 0, ev.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty else { return false }
        if ev.keyCode == 125 { selectedIndex = (selectedIndex + 1) % activeCount; return true }
        if ev.keyCode == 126 { selectedIndex = (selectedIndex - 1 + activeCount) % activeCount; return true }
        if ev.keyCode == 48 || ev.keyCode == 36 || ev.keyCode == 76 { return onAccept?() ?? false }
        return ev.keyCode == 53 ? (onDismiss?() ?? false) : false
    }
}

private struct MentionOutsideClickMonitor: NSViewRepresentable {
    let onOutsideClick: () -> Void
    final class Coordinator {
        weak var view: NSView?; var monitor: Any?; var cb: () -> Void; init(_ cb: @escaping () -> Void) { self.cb = cb }
        func start() { guard monitor == nil else { return }; monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown]) { [weak self] ev in guard let self, let v = self.view, v.window === ev.window else { self?.cb(); return ev }; if !v.bounds.contains(v.convert(ev.locationInWindow, from: nil)) { self.cb() }; return ev } }
        func stop() { if let m = monitor { NSEvent.removeMonitor(m); monitor = nil } }; deinit { stop() }
    }
    func makeCoordinator() -> Coordinator { Coordinator(onOutsideClick) }
    func makeNSView(context: Context) -> NSView { let v = NSView(frame: .zero); context.coordinator.view = v; context.coordinator.start(); return v }
    func updateNSView(_ v: NSView, context: Context) { context.coordinator.view = v; context.coordinator.cb = onOutsideClick }
    static func dismantleNSView(_ v: NSView, coordinator: Coordinator) { coordinator.stop() }
}

@MainActor enum ComposerMentionResolver {
    static func activeProjectSlug(_ s: IdeStore, overrideSlug: String = "") -> String { let ov = overrideSlug.trimmingCharacters(in: .whitespacesAndNewlines); return CalmRailModel.canonicalProjectSlug(ov.isEmpty ? (s.task?.project ?? s.selectedProject) : ov, projects: s.projects) }
    static func hasProjectFolder(_ s: IdeStore, overrideSlug: String = "", overrideFolder: String = "") -> Bool {
        if !overrideFolder.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || (s.inFolder && !s.activeCwd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) || !s.attachedPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
        let slug = activeProjectSlug(s, overrideSlug: overrideSlug); return !slug.isEmpty && (s.projects.first(where: { $0.slug == slug })?.hasFolder == true || s.resolvedProjectBaseDir(slug: slug) != nil)
    }
    static func activeQuery(s: IdeStore, text: String, editor: ChatTextView?, overrideSlug: String = "", overrideFolder: String = "") -> ComposerMentionQuery? { let f = hasProjectFolder(s, overrideSlug: overrideSlug, overrideFolder: overrideFolder); return editor?.activeMentionQuery(hasProjectFolder: f) ?? ComposerMentionParser.detect(in: text, hasProjectFolder: f) }
    @discardableResult static func dismissIfActive(s: IdeStore, text: String, editor: ChatTextView?, dismissed: inout String, overrideSlug: String = "", overrideFolder: String = "") -> Bool { guard let q = activeQuery(s: s, text: text, editor: editor, overrideSlug: overrideSlug, overrideFolder: overrideFolder), dismissed != q.rawToken else { return false }; dismissed = q.rawToken; return true }
}

struct ComposerMentionPopover: View {
    @ObservedObject var s: IdeStore; let text: String; let editor: ChatTextView?; var docked = false; var projectSlugOverride = ""; var folderOverride = ""
    @ObservedObject var controller: ComposerMentionController; @Binding var dismissed: String; @State private var hoveredId: String? = nil
    private var query: ComposerMentionQuery? { ComposerMentionResolver.activeQuery(s: s, text: text, editor: editor, overrideSlug: projectSlugOverride, overrideFolder: folderOverride) }
    private var slug: String { ComposerMentionResolver.activeProjectSlug(s, overrideSlug: projectSlugOverride) }
    private var baseDir: String? { !folderOverride.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? folderOverride : ((s.inFolder && !s.activeCwd.isEmpty) ? s.activeCwd : (slug.isEmpty ? nil : s.resolvedProjectBaseDir(slug: slug))) }
    private var scopedFiles: [ProjectFileEntry] { (!slug.isEmpty && s.rightPanelFilesSlug.caseInsensitiveCompare(slug) == .orderedSame) ? s.rightPanelProjectFiles : [] }
    private var mentionedPaths: [String] { FileMentionLinker.extractMentionedPaths(from: s.executionLog.suffix(40).map(\.text) + [s.task?.outcome ?? ""], preserveOrder: true) }
    var body: some View {
        let active = query, shown = active != nil && dismissed != active?.rawToken
        let files = (shown && active?.kind == .file) ? ComposerMentionParser.matchFiles(query: active!.query, projectFiles: scopedFiles, mentionedPaths: mentionedPaths) : []
        let acts = (shown && active?.kind == .slash) ? ComposerMentionParser.matchSlashActions(query: active!.query) : []
        let cnt = active?.kind == .file ? files.count : acts.count
        let _ = { if let q = active, shown, cnt > 0 { controller.sync(count: cnt, onAccept: { let i = min(max(0, controller.selectedIndex), cnt - 1); if q.kind == .file { pickFile(files[i], query: q) } else { pickAction(acts[i], query: q) }; return true }, onDismiss: { dismissed = q.rawToken; return true }) } else { controller.sync(count: 0, onAccept: nil, onDismiss: nil) } }()
        Group {
            if let q = active, shown {
                if q.kind == .file {
                    card {
                        if files.isEmpty { Text(s.rightPanelLoadingFiles ? "Loading project files…" : "No matching project files").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.vertical, 7) }
                        else { ForEach(Array(files.enumerated()), id: \.element.id) { i, f in row(id: f.id, selected: i == controller.selectedIndex, action: { pickFile(f, query: q) }) { FileTypeIcon(path: f.path, size: 13); Text(f.name).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1); let d = (f.path as NSString).deletingLastPathComponent; if !d.isEmpty && d != "." { Text(d).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle) }; Spacer(minLength: 4) } } }
                    }.onAppear { if !slug.isEmpty && s.rightPanelFilesSlug.caseInsensitiveCompare(slug) != .orderedSame { s.fetchProjectFiles(slug: slug) } }
                } else if !acts.isEmpty {
                    card { ForEach(Array(acts.enumerated()), id: \.element.id) { i, a in row(id: a.id, selected: i == controller.selectedIndex, action: { pickAction(a, query: q) }) { Image(systemName: a.icon).font(.system(size: 11.5, weight: .medium)).foregroundStyle(Ink.honey).frame(width: 14); Text(a.command).font(mono(12)).foregroundStyle(Ink.text).lineLimit(1); Text(a.subtitle).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.tail); Spacer(minLength: 4) } } }
                }
            }
        }.onChange(of: active?.rawToken) { _, next in controller.selectedIndex = 0; if next == nil && !dismissed.isEmpty { dismissed = "" } }.onDisappear { controller.sync(count: 0, onAccept: nil, onDismiss: nil) }
    }
    private func row<C: View>(id: String, selected: Bool, action: @escaping () -> Void, @ViewBuilder label: () -> C) -> some View {
        Button(action: action) { HStack(spacing: 8) { label() }.padding(.horizontal, 10).padding(.vertical, 6).background((selected || hoveredId == id) ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7)).contentShape(Rectangle()) }.buttonStyle(HandPlain()).handCursor().onHover { hoveredId = $0 ? id : (hoveredId == id ? nil : hoveredId) }
    }
    private func card<C: View>(@ViewBuilder _ content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 2) { content() }.padding(6).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line)).background(MentionOutsideClickMonitor { if let tok = query?.rawToken { dismissed = tok } }).shadow(color: .black.opacity(0.32), radius: 14, y: 6).padding(.horizontal, docked ? 18 : 0).padding(.top, docked ? 6 : 0)
    }
    private func pickFile(_ file: ProjectFileEntry, query: ComposerMentionQuery) {
        let p = (file.path.hasPrefix("/") || file.path.hasPrefix("~")) ? (file.path as NSString).expandingTildeInPath : baseDir.flatMap { d -> String? in let c = URL(fileURLWithPath: d).appendingPathComponent(file.path).standardized.path; return FileManager.default.fileExists(atPath: c) ? c : nil } ?? file.path
        dismissed = ""; editor?.replaceMentionRange(query.range, filePath: p)
    }
    private func pickAction(_ act: ComposerSlashAction, query: ComposerMentionQuery) { dismissed = ""; if act.enablePlanMode { s.mode = "plan"; s.flash("Plan mode enabled") }; editor?.replaceMentionRange(query.range, insertText: act.promptPrefix) }
}

@MainActor private final class QuickOpenKeyBox { var onKey: (NSEvent) -> Bool = { _ in false } }
private struct QuickOpenKeyMonitor: ViewModifier {
    let onKey: (NSEvent) -> Bool; @State private var monitor: Any? = nil; @State private var box = QuickOpenKeyBox()
    func body(content: Content) -> some View { let _ = { box.onKey = onKey }(); content.onAppear { guard monitor == nil else { return }; let b = box; monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in MainActor.assumeIsolated { b.onKey(ev) } ? nil : ev } }.onDisappear { if let m = monitor { NSEvent.removeMonitor(m); monitor = nil } } }
}

struct RightPanelQuickOpenView: View {
    @ObservedObject var s: IdeStore; let projectSlug: String; let localBaseDir: String?; let mentionedFiles: [ProjectFileEntry]; let onDismiss: () -> Void
    @State private var query = ""; @State private var selectedIndex = 0; @State private var hoveredId: String? = nil; @FocusState private var focused: Bool
    private var parsed: (query: String, line: Int?) { FuzzyFileMatcher.parseQuickOpenQuery(query) }
    private var scopedFiles: [ProjectFileEntry] { (!projectSlug.isEmpty && s.rightPanelFilesSlug.caseInsensitiveCompare(projectSlug) == .orderedSame) ? s.rightPanelProjectFiles : [] }
    private var matches: [ProjectFileEntry] { FuzzyFileMatcher.filter(projectFiles: scopedFiles, mentioned: mentionedFiles, query: parsed.query, limit: 14, includeNonRepoMentioned: true) }
    private func openFile(_ f: ProjectFileEntry) { _ = s.openFileTab(path: parsed.line.map { "\(f.path)#L\($0)" } ?? f.path, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir, title: f.name); onDismiss() }
    var body: some View {
        let items = matches
        ZStack(alignment: .top) {
            Color.black.opacity(0.32).contentShape(Rectangle()).onTapGesture { onDismiss() }
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").font(.system(size: 12)).foregroundStyle(Ink.faint)
                    TextField("Jump to file or file:line…", text: $query).textFieldStyle(.plain).font(Ink.bodyFont).foregroundStyle(Ink.text).focused($focused).onSubmit { let i = min(max(0, selectedIndex), max(0, items.count - 1)); if items.indices.contains(i) { openFile(items[i]) } }
                    if let ln = parsed.line { Text("L\(ln)").font(mono(11)).foregroundStyle(Ink.honey) }
                    Text("Esc").font(mono(10)).foregroundStyle(Ink.faint).padding(.horizontal, 5).frame(height: 18).background(Ink.bg, in: RoundedRectangle(cornerRadius: 4)).overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Ink.line))
                }.padding(.horizontal, 12).frame(height: 38).background(Ink.card); Hair()
                ScrollView {
                    VStack(alignment: .leading, spacing: 2) {
                        if s.rightPanelLoadingFiles && items.isEmpty { HStack(spacing: 8) { Spinner(); Text("Loading project files…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(12) }
                        else if items.isEmpty { Text(query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "No project files indexed yet." : "No matching files.").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(12) }
                        else {
                            ForEach(Array(items.enumerated()), id: \.element.id) { idx, f in
                                Button { openFile(f) } label: {
                                    HStack(spacing: 8) {
                                        FileTypeIcon(path: f.iconHint, size: 13); Text(f.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                                        let dir = f.path.lowercased().hasPrefix("/api/files/") ? f.taskTitle : (f.path as NSString).deletingLastPathComponent
                                        if !dir.isEmpty && dir != "." { Text(dir).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle) }
                                        Spacer(minLength: 4); if f.isMentioned { Text("Session").font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize() }
                                    }.padding(.horizontal, 10).padding(.vertical, 6).background((idx == selectedIndex || hoveredId == f.id) ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 7)).contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor().onHover { hoveredId = $0 ? f.id : (hoveredId == f.id ? nil : hoveredId) }
                            }
                        }
                    }.padding(6)
                }.frame(maxHeight: 300).scrollIndicators(.never)
            }.background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.strong)).shadow(color: .black.opacity(0.42), radius: 18, y: 8).padding(.horizontal, 12).padding(.top, 54)
        }
        .onAppear { selectedIndex = 0; focused = true; if !projectSlug.isEmpty && s.rightPanelFilesSlug.caseInsensitiveCompare(projectSlug) != .orderedSame { s.fetchProjectFiles(slug: projectSlug) } }
        .onChange(of: query) { _, _ in selectedIndex = 0 }
        .modifier(QuickOpenKeyMonitor { ev in
            guard ev.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty else { return false }
            if ev.keyCode == 53 { if VoiceEngine.shared.isActive { return false }; onDismiss(); return true }
            let cur = matches; guard !cur.isEmpty else { return false }
            if ev.keyCode == 125 { selectedIndex = (selectedIndex + 1) % cur.count; return true }
            if ev.keyCode == 126 { selectedIndex = (selectedIndex - 1 + cur.count) % cur.count; return true }
            return false
        })
    }
}
