import AppKit
import Foundation
import SwiftUI

struct ProjectFileEntry: Identifiable, Equatable {
    var id: String { path.lowercased() }
    let path: String
    let name: String
    let ext: String
    let size: Int
    let modified: Int64
    let isMarkdown: Bool
    let isMentioned: Bool
    let taskTitle: String
    let source: String
    var iconHint: String { !ext.isEmpty ? "f.\(ext)" : ((name as NSString).pathExtension.isEmpty ? path : name) }

    init(path: String, name: String? = nil, size: Int = 0, isMentioned: Bool = false, modified: Int64 = 0, ext: String? = nil, taskTitle: String = "", source: String = "") {
        self.path = path
        let nm = (name?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? (path as NSString).lastPathComponent
        self.name = nm.isEmpty ? path : nm
        let cleanExt = (ext?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()).flatMap { $0.isEmpty ? nil : $0 }
        self.ext = cleanExt ?? (self.name as NSString).pathExtension.lowercased()
        self.size = size
        self.modified = modified
        self.isMarkdown = ["md", "markdown", "mdx"].contains(self.ext)
        self.isMentioned = isMentioned
        self.taskTitle = taskTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        self.source = source.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

struct ProjectFileTreeNode: Identifiable, Equatable {
    let id: String
    let name: String
    let isFolder: Bool
    let folderPath: String
    let file: ProjectFileEntry?
    let fileCount: Int
    let children: [ProjectFileTreeNode]
}

struct ProjectFileTreeRow: Identifiable, Equatable {
    let id: String
    let node: ProjectFileTreeNode
    let depth: Int
    let isExpanded: Bool
}

enum ProjectFileTreeBuilder {
    private final class MutableFolder {
        let name: String
        let path: String
        var folders: [String: MutableFolder] = [:]
        var files: [ProjectFileEntry] = []
        init(name: String, path: String) { self.name = name; self.path = path }
        func buildChildren() -> ([ProjectFileTreeNode], Int) {
            var out: [ProjectFileTreeNode] = []
            var total = 0
            for f in folders.values.sorted(by: { $0.name.lowercased() < $1.name.lowercased() }) {
                var cur = f, displayName = f.name
                while cur.files.isEmpty && cur.folders.count == 1, let only = cur.folders.values.first {
                    displayName += "/\(only.name)"
                    cur = only
                }
                let (kids, cnt) = cur.buildChildren()
                guard cnt > 0 else { continue }
                total += cnt
                out.append(ProjectFileTreeNode(id: "dir:\(cur.path.lowercased())", name: displayName, isFolder: true, folderPath: cur.path, file: nil, fileCount: cnt, children: kids))
            }
            for entry in files.sorted(by: { $0.name.lowercased() < $1.name.lowercased() }) {
                total += 1
                out.append(ProjectFileTreeNode(id: "file:\(entry.id)", name: entry.name, isFolder: false, folderPath: "", file: entry, fileCount: 1, children: []))
            }
            return (out, total)
        }
    }

    static func isNonRepoPath(_ raw: String) -> Bool {
        let p = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/").lowercased()
        let stripped = p.hasPrefix("/") ? String(p.dropFirst()) : p
        return stripped.hasPrefix("api/files/") || stripped.hasPrefix("var/lib/hive/") || stripped.hasPrefix("private/var/lib/hive/")
            || stripped.hasPrefix("tmp/") || stripped.hasPrefix("private/tmp/") || stripped.hasPrefix("var/folders/") || stripped.hasPrefix("private/var/folders/")
            || p.hasPrefix("http://") || p.hasPrefix("https://")
    }

    private static func normalizedArtifactBasename(_ raw: String) -> String {
        let base = (raw as NSString).lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard let dash = base.firstIndex(of: "-"), dash > base.startIndex, base[..<dash].allSatisfy(\.isNumber) else { return base }
        let rest = String(base[base.index(after: dash)...])
        return rest.isEmpty ? base : rest
    }
    private static func apiFileRefKey(_ raw: String) -> String? {
        let p = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/").lowercased()
        let stripped = p.hasPrefix("/") ? String(p.dropFirst()) : p
        guard stripped.hasPrefix("api/files/") else { return nil }
        let tail = String(stripped.dropFirst("api/files/".count)).split(separator: "?", maxSplits: 1).first.map(String.init) ?? ""
        return tail.isEmpty ? nil : tail
    }
    static func parseServerArtifacts(_ rawItems: [Any]) -> [ProjectFileEntry] {
        var parsed: [(order: Int, entry: ProjectFileEntry)] = []
        for (idx, item) in rawItems.enumerated() {
            guard let d = item as? [String: Any] else { continue }
            let idVal = (d["id"] as? NSNumber)?.int64Value ?? 0
            let name = (d["name"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            var path = (d["path"] as? String ?? d["url"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if path.isEmpty { path = idVal > 0 ? "/api/files/\(idVal)" : (!name.isEmpty ? "/api/files/\(name)" : "") }
            if path.lowercased().hasPrefix("api/files/") { path = "/\(path)" }
            guard !path.isEmpty else { continue }
            let ext = d["ext"] as? String
            let sz = (d["size"] as? NSNumber)?.intValue ?? 0
            let mod = (d["modified"] as? NSNumber)?.int64Value ?? (d["at"] as? NSNumber)?.int64Value ?? 0
            let tt = d["task_title"] as? String ?? "", src = d["source"] as? String ?? ""
            parsed.append((idx, ProjectFileEntry(path: path, name: name.isEmpty ? nil : name, size: sz, isMentioned: true, modified: mod, ext: ext, taskTitle: tt, source: src)))
        }
        parsed.sort { a, b in a.entry.modified != b.entry.modified ? a.entry.modified > b.entry.modified : a.order < b.order }
        var out: [ProjectFileEntry] = [], seenPath: Set<String> = [], seenRef: Set<String> = [], seenBase: Set<String> = []
        for (_, e) in parsed {
            let rk = apiFileRefKey(e.path), bn = normalizedArtifactBasename(e.name)
            if !seenPath.insert(e.id).inserted { continue }
            if let rk, !seenRef.insert(rk).inserted { continue }
            if !bn.isEmpty && !seenBase.insert(bn).inserted { continue }
            out.append(e)
        }
        return out
    }
    static func mergeArtifactsAndMentioned(serverArtifacts: [ProjectFileEntry], mentionedFiles: [ProjectFileEntry]) -> [ProjectFileEntry] {
        var out: [ProjectFileEntry] = [], seenPath: Set<String> = [], seenRef: Set<String> = [], seenArtifactBase: Set<String> = []
        for a in serverArtifacts {
            let rk = apiFileRefKey(a.path), bn = normalizedArtifactBasename(a.name)
            guard seenPath.insert(a.id).inserted else { continue }
            if let rk, !seenRef.insert(rk).inserted { continue }
            if !bn.isEmpty { seenArtifactBase.insert(bn) }
            out.append(a)
        }
        for m in mentionedFiles {
            guard seenPath.insert(m.id).inserted else { continue }
            if let rk = apiFileRefKey(m.path), !seenRef.insert(rk).inserted { continue }
            if isNonRepoPath(m.path) {
                let bn = normalizedArtifactBasename(m.name)
                if !bn.isEmpty && !seenArtifactBase.insert(bn).inserted { continue }
            }
            out.append(m)
        }
        return out
    }

    @MainActor static func collectMentionedFiles(
        sessionTasks: [TaskItem], allTasks: [TaskItem], subagents: [SubagentItem],
        taskOutcomes: [Int: TaskOutcomeDetail], projectSlug: String, projects: [ProjectItem]
    ) -> [ProjectFileEntry] {
        let canon = CalmRailModel.canonicalProjectSlug(projectSlug, projects: projects), sessIds = Set(sessionTasks.map(\.id))
        var seenTaskIds: Set<Int> = [], sources: [(updated: Int64, orderId: Int, texts: [String])] = []
        func appendTask(_ t: TaskItem) {
            guard seenTaskIds.insert(t.id).inserted else { return }
            var txts = [t.outcome, t.progress, t.quote].filter { !$0.isEmpty }
            if let det = taskOutcomes[t.id] { txts += [det.outcome, det.quote].filter { !$0.isEmpty } }
            if !txts.isEmpty { sources.append((max(t.effectiveOutcomeAt, t.updated), t.id, txts)) }
        }
        for t in sessionTasks { appendTask(t) }
        for t in allTasks where t.status != "dropped" {
            if (!canon.isEmpty && CalmRailModel.canonicalProjectSlug(t.project, projects: projects) == canon) || (t.parentTaskId > 0 && sessIds.contains(t.parentTaskId)) { appendTask(t) }
        }
        for sub in subagents {
            var txts = [sub.summary, sub.activity, sub.prompt].filter { !$0.isEmpty }
            if sub.taskId > 0, let det = taskOutcomes[sub.taskId] { txts += [det.outcome, det.quote].filter { !$0.isEmpty } }
            if !txts.isEmpty { sources.append((sub.updated, max(0, sub.taskId), txts)) }
        }
        sources.sort { ($0.updated, $0.orderId) > ($1.updated, $1.orderId) }
        var out: [ProjectFileEntry] = [], seenPath: Set<String> = [], seenNonRepoName: [String: Int] = [:]
        for src in sources {
            for p in FileMentionLinker.extractMentionedPaths(from: src.texts, preserveOrder: true) {
                let norm = p.trimmingCharacters(in: .whitespacesAndNewlines), key = norm.lowercased()
                guard !norm.isEmpty, seenPath.insert(key).inserted else { continue }
                let entry = ProjectFileEntry(path: norm, isMentioned: true)
                if isNonRepoPath(norm) {
                    let bn = entry.name.lowercased()
                    if let idx = seenNonRepoName[bn] {
                        if norm.lowercased().hasPrefix("/api/files/") && !out[idx].path.lowercased().hasPrefix("/api/files/") { out[idx] = entry }
                        continue
                    }
                    seenNonRepoName[bn] = out.count
                }
                out.append(entry)
            }
        }
        return out
    }

    static func relativePath(for raw: String, baseDir: String? = nil) -> String {
        var p = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        if let bd = baseDir?.trimmingCharacters(in: .whitespacesAndNewlines), !bd.isEmpty {
            let normBase = bd.replacingOccurrences(of: "\\", with: "/").trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            let trimmed = p.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if trimmed.lowercased().hasPrefix(normBase.lowercased() + "/") {
                p = String(trimmed.dropFirst(normBase.count + 1))
            }
        }
        while p.hasPrefix("./") { p.removeFirst(2) }
        while p.hasPrefix("/") { p.removeFirst() }
        return p
    }

    static func buildTree(from files: [ProjectFileEntry], baseDir: String? = nil) -> [ProjectFileTreeNode] {
        let root = MutableFolder(name: "", path: "")
        var seen: Set<String> = []
        for entry in files {
            guard !isNonRepoPath(entry.path), seen.insert(entry.id).inserted else { continue }
            let rel = relativePath(for: entry.path, baseDir: baseDir)
            let comps = rel.split(separator: "/").map(String.init).filter { !$0.isEmpty && $0 != "." }
            guard !comps.isEmpty else { continue }
            var cur = root
            for dir in comps.dropLast() {
                let key = dir.lowercased()
                let nextPath = cur.path.isEmpty ? dir : "\(cur.path)/\(dir)"
                if let existing = cur.folders[key] {
                    cur = existing
                } else {
                    let created = MutableFolder(name: dir, path: nextPath)
                    cur.folders[key] = created
                    cur = created
                }
            }
            cur.files.append(entry)
        }
        return root.buildChildren().0
    }

    static func defaultExpandedFolders(for nodes: [ProjectFileTreeNode]) -> Set<String> {
        if nodes.count == 1, nodes[0].isFolder { return [nodes[0].folderPath] }
        return []
    }

    static func flatten(nodes: [ProjectFileTreeNode], expanded: Set<String>, forceExpandAll: Bool = false, depth: Int = 0) -> [ProjectFileTreeRow] {
        var out: [ProjectFileTreeRow] = []
        for n in nodes {
            let isExp = n.isFolder && (forceExpandAll || expanded.contains(n.folderPath))
            out.append(ProjectFileTreeRow(id: n.id, node: n, depth: depth, isExpanded: isExp))
            if isExp {
                out.append(contentsOf: flatten(nodes: n.children, expanded: expanded, forceExpandAll: forceExpandAll, depth: depth + 1))
            }
        }
        return out
    }
}

extension IdeStore {
    func resolvedProjectBaseDir(slug rawSlug: String) -> String? {
        let slug = CalmRailModel.canonicalProjectSlug(rawSlug, projects: projects)
        guard !slug.isEmpty,
              let rawPath = projects.first(where: { $0.slug == slug && !$0.path.isEmpty })?.path else { return nil }
        let resolved = Self.resolveLocalPath(rawPath, slug: slug)
        return resolved.isEmpty ? nil : resolved
    }

    @discardableResult
    func openFileInRightPanel(target raw: String, projectSlug: String? = nil, baseDir: String? = nil, title: String? = nil) -> Bool {
        openFileTab(path: raw, projectSlug: projectSlug, baseDir: baseDir, title: title) != nil
    }

    func fetchProjectFiles(slug rawSlug: String, force: Bool = false) {
        let slug = CalmRailModel.canonicalProjectSlug(rawSlug, projects: projects)
        guard !slug.isEmpty else {
            rightPanelProjectFiles = []
            rightPanelProjectArtifacts = []
            rightPanelFilesSlug = ""
            return
        }
        if !force && rightPanelFilesSlug == slug && (!rightPanelProjectFiles.isEmpty || !rightPanelProjectArtifacts.isEmpty) { return }
        if rightPanelLoadingFiles && rightPanelFilesSlug == slug { return }
        if rightPanelFilesSlug != slug { rightPanelProjectFiles = []; rightPanelProjectArtifacts = [] }
        rightPanelFilesSlug = slug
        rightPanelLoadingFiles = true
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        Task {
            defer { if rightPanelFilesSlug == slug { rightPanelLoadingFiles = false } }
            guard let res = await api("GET", "/api/projects/\(enc)/files", timeout: 15, idempotent: true, silent: true) else { return }
            guard rightPanelFilesSlug == slug else { return }
            let rawItems: [Any] = {
                if let d = res as? [String: Any] {
                    return (d["files"] as? [Any]) ?? (d["items"] as? [Any]) ?? []
                }
                return (res as? [Any]) ?? []
            }()
            let rawArtifacts: [Any] = (res as? [String: Any])?["artifacts"] as? [Any] ?? []
            var parsed: [ProjectFileEntry] = []
            var seen: Set<String> = []
            for item in rawItems {
                if let p = item as? String, !p.isEmpty {
                    let entry = ProjectFileEntry(path: p)
                    if seen.insert(entry.id).inserted { parsed.append(entry) }
                } else if let d = item as? [String: Any] {
                    let p = (d["path"] as? String) ?? (d["rel_path"] as? String) ?? (d["name"] as? String) ?? ""
                    guard !p.isEmpty else { continue }
                    let nm = d["name"] as? String
                    let sz = (d["size"] as? NSNumber)?.intValue ?? 0
                    let mod = (d["modified"] as? NSNumber)?.int64Value ?? 0
                    let entry = ProjectFileEntry(path: p, name: nm, size: sz, modified: mod, ext: d["ext"] as? String)
                    if seen.insert(entry.id).inserted { parsed.append(entry) }
                }
            }
            parsed.sort { a, b in
                if a.isMarkdown != b.isMarkdown { return a.isMarkdown }
                return a.path.lowercased() < b.path.lowercased()
            }
            rightPanelProjectFiles = parsed
            rightPanelProjectArtifacts = ProjectFileTreeBuilder.parseServerArtifacts(rawArtifacts)
        }
    }

    func assignFolderToSession(_ t: TaskItem) {
        guard t.id > 0 else { return }
        let p = NSOpenPanel()
        p.canChooseDirectories = true
        p.canChooseFiles = false
        p.prompt = "Assign Folder"
        guard p.runModal() == .OK, let url = p.url else { return }
        let fallbackSlug = projects.first { $0.path == url.path }?.slug ?? url.lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")
        Task {
            var res = await api("POST", "/api/tasks/\(t.id)/assign-folder", body: ["folder": url.path, "path": url.path, "node": "mac"], timeout: 15, silent: true) as? [String: Any]
            if res == nil {
                res = await api("POST", "/api/tasks/\(t.id)/workspace", body: ["path": url.path, "node": "mac"], timeout: 15) as? [String: Any]
            }
            let returnedSlug = (res?["slug"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                ?? (res?["project"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            if res?["ok"] as? Bool == true || returnedSlug != nil {
                let nextSlug = returnedSlug ?? fallbackSlug
                for i in tasks.indices where tasks[i].id == t.id || (t.agentId > 0 && tasks[i].agentId == t.agentId) {
                    tasks[i].project = nextSlug
                }
                if loadedTask?.id == t.id { loadedTask?.project = nextSlug }
                flash("Promoted to Project: \(url.lastPathComponent)")
            } else {
                flash("Couldn’t assign folder to session")
            }
            refreshState()
        }
    }
}

struct ProjectChangeItem: Identifiable, Equatable {
    var id: String { path }
    let path: String
    let status: String
    let added: Int
    let removed: Int
    let modifiedMs: Int64
    let isGit: Bool

    var name: String { (path as NSString).lastPathComponent }
}

private struct SubagentWaitingReplyBar: View {
    @ObservedObject var s: IdeStore
    let sub: SubagentItem
    let taskId: Int
    @State private var draft = ""
    @State private var sending = false
    @FocusState private var focused: Bool

    private var cleanDraft: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var blank: Bool { cleanDraft.isEmpty || sending || taskId <= 0 }
    private func send() {
        let text = cleanDraft; guard !text.isEmpty, taskId > 0, !sending else { return }
        let saved = draft; draft = ""; sending = true
        s.replyToSubagent(taskId: taskId, text: text) { ok in sending = false; if !ok && draft.isEmpty { draft = saved } }
    }
    var body: some View {
        let name = sub.name.trimmingCharacters(in: .whitespacesAndNewlines)
        VStack(spacing: 0) {
            Hair()
            HStack(alignment: .bottom, spacing: 8) {
                TextField(name.isEmpty ? "Write a reply…" : "Reply to \(name)…", text: $draft, axis: .vertical)
                    .textFieldStyle(.plain).font(Ink.bodyFont).foregroundStyle(Ink.text).lineLimit(1...4)
                    .focused($focused).onSubmit { send() }.padding(.vertical, 5).padding(.leading, 4)
                Button(action: send) {
                    Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold))
                        .foregroundStyle(blank ? Ink.honey : Ink.onHoney).frame(width: 28, height: 28)
                        .background(blank ? Ink.honey.opacity(0.28) : Ink.honey, in: Circle())
                }.buttonStyle(HandPlain()).handCursor().disabled(blank).help("Send reply")
            }
            .padding(.leading, 10).padding(.trailing, 7).padding(.vertical, 6)
            .background(Ink.card, in: RoundedRectangle(cornerRadius: 18))
            .overlay(RoundedRectangle(cornerRadius: 18).strokeBorder(Ink.strong))
            .padding(.horizontal, 12).padding(.vertical, 10).background(Ink.bg)
        }
        .onAppear { focused = true }.onChange(of: sub.id) { _, _ in draft = ""; sending = false }
    }
}

struct RightPanelResizeHandle: View {
    @ObservedObject var s: IdeStore
    @State private var dragStartWidth: CGFloat? = nil
    @State private var hovering = false

    var body: some View {
        Rectangle()
            .fill(hovering || dragStartWidth != nil ? Ink.honey.opacity(0.6) : Ink.line)
            .frame(width: hovering || dragStartWidth != nil ? 2 : 1)
            .frame(width: 6)
            .contentShape(Rectangle())
            .onHover { on in
                if on && !hovering { hovering = true; NSCursor.resizeLeftRight.push() }
                else if !on && hovering { hovering = false; NSCursor.pop() }
            }
            .onDisappear { if hovering { NSCursor.pop(); hovering = false } }
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { val in
                        if dragStartWidth == nil { dragStartWidth = s.rightPanelWidth }
                        let base = dragStartWidth ?? s.rightPanelWidth
                        let next = min(max(base - val.translation.width, 320), 860)
                        s.rightPanelWidth = next
                    }
                    .onEnded { _ in
                        dragStartWidth = nil
                        UserDefaults.standard.set(Double(s.rightPanelWidth), forKey: "hive.rightPanelWidth")
                    }
            )
            .help("Drag to resize right panel")
    }
}

private struct RightPanelEscapeModifier: ViewModifier {
    @ObservedObject var s: IdeStore
    let blocked: Bool
    @State private var monitor: Any? = nil

    func body(content: Content) -> some View {
        content
            .onAppear {
                guard monitor == nil else { return }
                monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
                    guard ev.keyCode == 53 else { return ev }
                    guard !blocked, !VoiceEngine.shared.isActive, s.rightPanelOpen, s.rightPanelFullscreen else { return ev }
                    guard NSApp.keyWindow == NSApp.mainWindow || NSApp.mainWindow == nil else { return ev }
                    Task { @MainActor in s.rightPanelFullscreen = false }
                    return nil
                }
            }
            .onDisappear {
                if let m = monitor { NSEvent.removeMonitor(m); monitor = nil }
            }
    }
}

extension View {
    func rightPanelEscapeHandler(s: IdeStore, blocked: Bool) -> some View {
        modifier(RightPanelEscapeModifier(s: s, blocked: blocked))
    }
}

struct ProjectChangesPane: View {
    @ObservedObject var s: IdeStore
    let projectSlug: String
    let localBaseDir: String?
    let onQuote: (String) -> Void

    @State private var loading = false
    @State private var isGit = false
    @State private var branch = ""
    @State private var files: [ProjectChangeItem] = []
    @State private var selectedFile: ProjectChangeItem? = nil
    @State private var diffText = ""
    @State private var loadingDiff = false
    @State private var loadError = ""
    @State private var loadedSlug = ""
    @State private var showLineQuotes = false

    private var diffLines: [(lineNum: Int, text: String)] {
        guard !diffText.isEmpty else { return [] }
        var out: [(Int, String)] = []
        var cur = 0
        let hre = try? NSRegularExpression(pattern: #"^@@ -\d+(?:,\d+)? \+(\d+)"#)
        for raw in diffText.components(separatedBy: "\n") {
            if let hre, let m = hre.firstMatch(in: raw, range: NSRange(location: 0, length: (raw as NSString).length)),
               m.range(at: 1).location != NSNotFound,
               let n = Int((raw as NSString).substring(with: m.range(at: 1))) {
                cur = n
                continue
            }
            if raw.hasPrefix("diff ") || raw.hasPrefix("index ") || raw.hasPrefix("---") || raw.hasPrefix("+++") { continue }
            if raw.hasPrefix("+") {
                out.append((max(1, cur), String(raw.dropFirst())))
                cur += 1
            } else if raw.hasPrefix("-") {
                out.append((max(1, cur), String(raw.dropFirst())))
            } else if raw.hasPrefix(" ") {
                cur += 1
            }
        }
        return Array(out.prefix(80))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                if let sel = selectedFile {
                    Button { selectedFile = nil; diffText = ""; showLineQuotes = false } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "chevron.left").font(.system(size: 13, weight: .semibold))
                            Text("Changes").font(Ink.metaFont(.medium))
                        }.foregroundStyle(Ink.muted).frame(minHeight: 30).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Text(sel.name).font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 4)
                    if !diffLines.isEmpty {
                        Button(showLineQuotes ? "Hide lines" : "Quote line") { showLineQuotes.toggle() }
                            .buttonStyle(HandPlain()).handCursor()
                            .font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey)
                    }
                    Button("Open file") { _ = s.openFileTab(path: sel.path, projectSlug: projectSlug, baseDir: localBaseDir) }
                        .buttonStyle(HandPlain()).handCursor()
                        .font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 7).frame(height: 22)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                    Button("Quote file") { onQuote("> `\(sel.path)`") }
                        .buttonStyle(HandPlain()).handCursor()
                        .font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 7).frame(height: 22)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 5))
                        .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                } else {
                    Text(isGit ? (branch.isEmpty ? "Changes" : "Changes (\(branch))") : "Recent files")
                        .font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 4)
                    if !projectSlug.isEmpty {
                        Button { loadChanges(force: true) } label: {
                            Image(systemName: "arrow.clockwise").font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.muted)
                                .frame(width: 30, height: 30)
                                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7))
                                .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().help("Refresh changes")
                    }
                }
            }
            .padding(.horizontal, 12).frame(height: 42)
            .background(Ink.card)
            Hair()
            if let sel = selectedFile {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if loadingDiff {
                            HStack(spacing: 8) { Spinner(); Text("Loading diff…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(12)
                        } else if showLineQuotes && !diffLines.isEmpty {
                            Card {
                                ForEach(Array(diffLines.enumerated()), id: \.offset) { idx, row in
                                    if idx > 0 { Hair() }
                                    Button {
                                        let snip = row.text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(140)
                                        onQuote("> `\(sel.path):\(row.lineNum)` \(snip)")
                                    } label: {
                                        HStack(spacing: 8) {
                                            Text("\(row.lineNum)").font(mono(11).monospacedDigit()).foregroundStyle(Ink.faint).frame(width: 34, alignment: .trailing)
                                            Text(row.text.trimmingCharacters(in: .whitespacesAndNewlines)).font(mono(11.5)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                            Text("Quote").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey)
                                        }.padding(.horizontal, 10).padding(.vertical, 6).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor()
                                }
                            }
                        } else if diffText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Text("No diff available for \(sel.path).").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(12)
                        } else {
                            DiffOutcomeView(diff: diffText)
                        }
                    }.padding(12)
                }.scrollIndicators(.never)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if projectSlug.isEmpty {
                            Text("Open a project to inspect modified files.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                        } else if loading && files.isEmpty {
                            HStack(spacing: 8) { Spinner(); Text("Checking changes…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(14)
                        } else if !loadError.isEmpty && files.isEmpty {
                            Text(loadError).font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                        } else if files.isEmpty {
                            Text(isGit ? "Working tree clean." : "No recent file changes found.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                        } else {
                            FlatHairlineList {
                                ForEach(Array(files.enumerated()), id: \.element.id) { idx, item in
                                    if idx > 0 { Hair() }
                                    HStack(spacing: 8) {
                                        Button { _ = s.openFileTab(path: item.path, projectSlug: projectSlug, baseDir: localBaseDir) } label: {
                                            FileTypeIcon(path: item.path)
                                        }.buttonStyle(HandPlain()).handCursor().help("Open \(item.name)")
                                        Button {
                                            if item.isGit { loadDiff(for: item) }
                                            else { _ = s.openFileInRightPanel(target: item.path, projectSlug: projectSlug, baseDir: localBaseDir) }
                                        } label: {
                                            HStack(spacing: 8) {
                                                VStack(alignment: .leading, spacing: 1) {
                                                    Text(item.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                                                    if item.path != item.name { Text(item.path).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle) }
                                                }.frame(maxWidth: .infinity, alignment: .leading)
                                                if item.isGit {
                                                    HStack(spacing: 4) {
                                                        if item.added > 0 { Text("+\(item.added)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.good) }
                                                        if item.removed > 0 { Text("-\(item.removed)").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.alert) }
                                                        if item.added == 0 && item.removed == 0 { Text(item.status.capitalized).font(Ink.metaFont).foregroundStyle(Ink.faint) }
                                                    }.fixedSize()
                                                } else if item.modifiedMs > 0 { Text(IdeStore.ago(s.now, item.modifiedMs)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
                                                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                            }.contentShape(Rectangle())
                                        }.buttonStyle(HandPlain()).handCursor().help(item.path)
                                    }.padding(.horizontal, 6).padding(.vertical, 8)
                                    .contextMenu { Button("Open file tab") { _ = s.openFileInRightPanel(target: item.path, projectSlug: projectSlug, baseDir: localBaseDir) } }
                                }
                            }
                        }
                    }.padding(12)
                }.scrollIndicators(.never)
            }
        }
        .onAppear { loadChanges(force: false) }
        .onChange(of: projectSlug) { _, _ in
            selectedFile = nil; diffText = ""; files = []; loadedSlug = ""; showLineQuotes = false
            loadChanges(force: true)
        }
    }

    private func loadChanges(force: Bool) {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !slug.isEmpty else { files = []; isGit = false; branch = ""; return }
        if !force && loadedSlug == slug && !files.isEmpty { return }
        loadedSlug = slug
        loading = true
        loadError = ""
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        Task {
            defer { if loadedSlug == slug { loading = false } }
            guard let res = await s.api("GET", "/api/projects/\(enc)/changes", timeout: 12, idempotent: true, silent: true) as? [String: Any] else {
                loadError = "Changes view unavailable right now."
                return
            }
            guard loadedSlug == slug else { return }
            let gitFlag = (res["is_git"] as? Bool) ?? false
            isGit = gitFlag
            branch = res["branch"] as? String ?? ""
            let arr = res["files"] as? [[String: Any]] ?? []
            files = arr.compactMap { d in
                let p = (d["path"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !p.isEmpty else { return nil }
                return ProjectChangeItem(
                    path: p,
                    status: d["status"] as? String ?? "modified",
                    added: (d["added"] as? NSNumber)?.intValue ?? 0,
                    removed: (d["removed"] as? NSNumber)?.intValue ?? 0,
                    modifiedMs: (d["modified_ms"] as? NSNumber)?.int64Value ?? 0,
                    isGit: gitFlag
                )
            }
        }
    }

    private func loadDiff(for item: ProjectChangeItem) {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !slug.isEmpty else { return }
        selectedFile = item
        diffText = ""
        showLineQuotes = false
        loadingDiff = true
        let enc = slug.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? slug
        var comps = URLComponents()
        comps.queryItems = [URLQueryItem(name: "file", value: item.path)]
        let q = comps.percentEncodedQuery ?? ""
        Task {
            defer { loadingDiff = false }
            guard let res = await s.api("GET", "/api/projects/\(enc)/changes?\(q)", timeout: 15, idempotent: true, silent: true) as? [String: Any] else { return }
            if selectedFile?.path == item.path { diffText = res["diff"] as? String ?? "" }
        }
    }
}

struct CalmRailRightPanel: View {
    @ObservedObject var s: IdeStore
    let projectSlug: String
    let localBaseDir: String?
    let sessionItem: TaskItem?
    let sessionTasks: [TaskItem]
    let sortedSubs: [SubagentItem]
    let onPickElement: (WorkspaceElementRef) -> Void
    var onQuote: ((String) -> Void)? = nil
    let onClose: () -> Void

    @State private var openedSubSteps: Set<Int> = []
    @State private var fileFilter = ""
    @State private var expandedFolders: Set<String> = []
    @State private var initializedTreeSlug = ""
    @State private var hoveredTabId: String? = nil
    @FocusState private var terminalFocused: Bool

    static func dedupeSubagents(_ list: [SubagentItem]) -> [SubagentItem] {
        var out: [SubagentItem] = []
        let canonId = { (sub: SubagentItem) -> String in
            if sub.taskId > 0 { return "task:\(sub.taskId)" }
            let t = sub.id.trimmingCharacters(in: .whitespacesAndNewlines)
            if let n = Int(t), n > 0 { return "task:\(n)" }
            for p in ["task:", "task-"] where t.lowercased().hasPrefix(p) { if let n = Int(t.dropFirst(p.count)), n > 0 { return "task:\(n)" } }
            return t.lowercased()
        }
        let cleanName = { (raw: String) -> String in
            let c = CalmRailModel.cleanTitle(raw).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return ["", "subagent", "worker", "agent"].contains(c) ? "" : c
        }
        let normSt = { (raw: String) -> String in
            switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "", "working", "running", "active", "in_progress", "inprogress": return "working"
            case "done", "completed", "complete": return "done"
            case "error", "failed": return "error"
            case "needs", "paused": return "needs"
            default: return raw.lowercased()
            }
        }
        for sub in list {
            let cid = canonId(sub), nm = cleanName(sub.name), st = normSt(sub.status)
            let hit = out.firstIndex { ex in
                let xcid = canonId(ex), xnm = cleanName(ex.name)
                return (!cid.isEmpty && cid == xcid) || (sub.taskId > 0 && ex.taskId == sub.taskId)
                    || (!nm.isEmpty && !xnm.isEmpty && nm == xnm && (normSt(ex.status) == st || ex.taskId == 0 || sub.taskId == 0))
            }
            guard let idx = hit else { out.append(sub); continue }
            let ex = out[idx]
            let preferNew = (sub.taskId > 0 && ex.taskId == 0) || (sub.updated > ex.updated) || (sub.updated == ex.updated && normSt(ex.status) == "working" && st != "working")
            let w = preferNew ? sub : ex, o = preferNew ? ex : sub
            out[idx] = SubagentItem(
                id: (w.taskId > 0 || o.taskId == 0) ? (w.id.isEmpty ? o.id : w.id) : o.id,
                kind: w.kind.isEmpty ? o.kind : w.kind,
                name: !cleanName(w.name).isEmpty ? w.name : (!cleanName(o.name).isEmpty ? o.name : w.name),
                status: w.status.isEmpty ? o.status : w.status,
                prompt: w.prompt.isEmpty ? o.prompt : w.prompt,
                summary: w.summary.count >= o.summary.count ? w.summary : o.summary,
                activity: w.activity.isEmpty ? o.activity : w.activity,
                device: w.device.isEmpty ? o.device : w.device,
                model: w.model.isEmpty ? o.model : w.model,
                effort: w.effort.isEmpty ? o.effort : w.effort,
                taskId: max(w.taskId, o.taskId), updated: max(w.updated, o.updated), hasHistory: w.hasHistory || o.hasHistory,
                needsKind: w.needsKind.isEmpty ? o.needsKind : w.needsKind, needsIsError: w.needsIsError || o.needsIsError,
                why: w.why.isEmpty ? o.why : w.why, need: w.need.isEmpty ? o.need : w.need,
                humanRequired: w.humanRequired || o.humanRequired, hasPendingApproval: w.hasPendingApproval || o.hasPendingApproval,
                targetTaskIds: Array(Set(w.targetTaskIds + o.targetTaskIds)).sorted()
            )
        }
        return out
    }
    private var dedupedSubs: [SubagentItem] { Self.dedupeSubagents(sortedSubs) }
    private var ownerWaitingSubs: [SubagentItem] { dedupedSubs.filter(\.isOwnerWaiting) }
    private var activeSubs: [SubagentItem] { dedupedSubs.filter(\.isWorking) }
    private var pausedSubs: [SubagentItem] {
        dedupedSubs.filter { ($0.isPausedOrError || $0.status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "needs") && $0.taskId > 0 }
    }

    private var subagentsTabLabel: String {
        if !ownerWaitingSubs.isEmpty { return "Waiting (\(ownerWaitingSubs.count))" }
        if !activeSubs.isEmpty { return "Subagents (\(activeSubs.count))" }
        if !dedupedSubs.isEmpty { return "Subagents (\(dedupedSubs.count))" }
        return "Subagents"
    }

    private var scopedServerArtifacts: [ProjectFileEntry] {
        guard !projectSlug.isEmpty, s.rightPanelFilesSlug.caseInsensitiveCompare(projectSlug) == .orderedSame else { return [] }
        return s.rightPanelProjectArtifacts
    }

    private var mentionedFiles: [ProjectFileEntry] {
        let localMentioned = ProjectFileTreeBuilder.collectMentionedFiles(
            sessionTasks: sessionTasks, allTasks: s.allTasks, subagents: dedupedSubs,
            taskOutcomes: s.taskOutcomes, projectSlug: projectSlug, projects: s.projects
        )
        return ProjectFileTreeBuilder.mergeArtifactsAndMentioned(serverArtifacts: scopedServerArtifacts, mentionedFiles: localMentioned)
    }

    private var filteredMentionedFiles: [ProjectFileEntry] {
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return mentionedFiles }
        return mentionedFiles.filter { $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q) || $0.taskTitle.lowercased().contains(q) }
    }

    private var filteredTreeFiles: [ProjectFileEntry] {
        guard !projectSlug.isEmpty, s.rightPanelFilesSlug.caseInsensitiveCompare(projectSlug) == .orderedSame else { return [] }
        var seen: Set<String> = []
        var out: [ProjectFileEntry] = []
        for f in s.rightPanelProjectFiles where !ProjectFileTreeBuilder.isNonRepoPath(f.path) {
            if seen.insert(f.id).inserted { out.append(f) }
        }
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return q.isEmpty ? out : out.filter { $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q) }
    }

    var body: some View {
        let activeTab = s.activeRightPanelTab
        VStack(spacing: 0) {
            panelHeader
            Hair()
            if let tab = activeTab {
                switch tab.kind {
                case .empty: emptyTabBody(tab)
                case .terminal: terminalTabBody
                case .subagents: subagentsBody
                case .subagent: subagentTabBody(tab)
                case .files: filesBody
                case .file: fileTabBody(tab)
                case .changes:
                    ProjectChangesPane(s: s, projectSlug: projectSlug, localBaseDir: localBaseDir, onQuote: { snippet in
                        if let onQuote { onQuote(snippet) } else { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(snippet, forType: .string); s.flash("Copied quote") }
                    })
                case .browser:
                    ProjectBrowserPanel(
                        s: s, tabId: tab.id, initialURL: tab.url, projectSlug: projectSlug, sessionTasks: sessionTasks,
                        onPickElement: onPickElement, onURLChanged: { url, title in s.updateBrowserTabURL(tabId: tab.id, url: url, pageTitle: title) },
                        onSendConsoleErrors: { snippet in
                            if let onQuote { onQuote(snippet) } else { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(snippet, forType: .string); s.flash("Copied console errors") }
                        }
                    ).id(tab.id)
                }
            } else {
                VStack(spacing: 10) {
                    Text("No open panel tabs").font(Ink.bodyFont).foregroundStyle(Ink.faint)
                    Button("New Tab") { _ = s.openEmptyTab(projectSlug: projectSlug) }.buttonStyle(Pill())
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Ink.bg)
        .overlay {
            if s.rightPanelQuickOpen {
                RightPanelQuickOpenView(s: s, projectSlug: projectSlug, localBaseDir: localBaseDir, mentionedFiles: mentionedFiles, onDismiss: { s.rightPanelQuickOpen = false })
            }
        }
        .onAppear {
            if !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
        }
        .onChange(of: projectSlug) { _, next in
            fileFilter = ""; expandedFolders = []; initializedTreeSlug = ""
            s.rightPanelFileModel.target = nil; s.rightPanelShowFilesList = true
            if !next.isEmpty { s.fetchProjectFiles(slug: next) }
            else { s.rightPanelProjectFiles = []; s.rightPanelProjectArtifacts = []; s.rightPanelFilesSlug = "" }
        }
        .onChange(of: s.activeRightPanelTabId) { _, _ in
            if s.activeRightPanelTab?.kind == .files && !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
        }
    }

    private var panelHeader: some View {
        let tabs = s.rightPanelTabs
        let activeId = s.activeRightPanelTabId
        return HStack(spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    ForEach(tabs) { tab in
                        dynamicPanelTab(tab, on: tab.id == activeId)
                    }
                    Button { _ = s.openEmptyTab(projectSlug: projectSlug) } label: {
                        Image(systemName: "plus").font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Ink.muted)
                            .frame(width: 30, height: 30).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor().help("New Tab")
                }
            }
            Button { s.rightPanelFullscreen.toggle() } label: {
                Image(systemName: s.rightPanelFullscreen ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(s.rightPanelFullscreen ? Ink.honey : Ink.muted)
                    .frame(width: 32, height: 32)
                    .background(s.rightPanelFullscreen ? Ink.honeyBg : Ink.card, in: RoundedRectangle(cornerRadius: 7))
                    .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(s.rightPanelFullscreen ? Ink.honey.opacity(0.45) : Ink.line))
            }
            .buttonStyle(HandPlain()).handCursor()
            .help(s.rightPanelFullscreen ? "Exit full screen" : "Expand panel to full screen")
        }
        .padding(.horizontal, 10)
        .frame(height: 48)
        .background(Ink.side)
    }

    private func dynamicPanelTab(_ tab: RightPanelTabItem, on: Bool) -> some View {
        let label = tab.kind == .subagents ? subagentsTabLabel : tab.title
        let showClose = tab.closable && (on || hoveredTabId == tab.id)
        return HStack(spacing: 4) {
            Button { s.selectRightPanelTab(id: tab.id) } label: {
                HStack(spacing: 5) {
                    if tab.kind == .file {
                        let iconPath = ((tab.target as NSString).pathExtension.isEmpty && !(tab.title as NSString).pathExtension.isEmpty) ? tab.title : (tab.target.isEmpty ? tab.title : tab.target)
                        FileTypeIcon(path: iconPath, size: 11)
                    }
                    Text(label).font(Ink.metaFont(.medium)).foregroundStyle(on ? Ink.text : Ink.muted).lineLimit(1).frame(maxWidth: 132, alignment: .leading)
                }
            }.buttonStyle(HandPlain()).handCursor()
            if showClose {
                Button { s.closeRightPanelTab(id: tab.id) } label: {
                    Image(systemName: "xmark").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).frame(width: 14, height: 14).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().help("Close tab")
            }
        }
        .padding(.leading, 8).padding(.trailing, showClose ? 4 : 8).frame(height: 26)
        .background(on ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6))
        .onHover { over in hoveredTabId = over ? tab.id : (hoveredTabId == tab.id ? nil : hoveredTabId) }
        .fixedSize()
    }

    // @synthesis: Decluttered single-line New Tab launcher & Subagents rows without duplicate New Tab heading or row subtitles.
    private func emptyLauncherRow(_ icon: String, _ title: String, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 10) {
                Image(systemName: icon).font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.muted).frame(width: 18)
                Text(title).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
            }.padding(.horizontal, 10).frame(minHeight: 38).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor()
    }

    @ViewBuilder private func emptyTabBody(_ tab: RightPanelTabItem) -> some View {
        let liveSubs: [SubagentItem] = { var seen: Set<String> = []; return (ownerWaitingSubs + activeSubs).filter { seen.insert($0.id).inserted } }()
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                FlatHairlineList {
                    emptyLauncherRow("doc.text", "Open File") {
                        _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "builtin:files", kind: .files, title: "Files", projectSlug: projectSlug))
                        if !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
                    }
                    Hair()
                    emptyLauncherRow("terminal", "Terminal") {
                        _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "terminal:\(UUID().uuidString.prefix(8))", kind: .terminal, title: "Terminal", projectSlug: projectSlug))
                    }
                    Hair()
                    emptyLauncherRow("globe", "Browser") {
                        let url = s.rightPanelBrowserURL
                        _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "browser:\(UUID().uuidString.prefix(8))", kind: .browser, title: IdeStore.browserTabLabel(url: url, pageTitle: ""), url: url, projectSlug: projectSlug))
                    }
                    Hair()
                    emptyLauncherRow("arrow.left.arrow.right", "Review Changes") {
                        _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "builtin:changes", kind: .changes, title: "Changes", projectSlug: projectSlug))
                    }
                }
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text("Subagents").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                        Spacer()
                        if !liveSubs.isEmpty { Text("\(liveSubs.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                    }.padding(.horizontal, 2)
                    FlatHairlineList {
                        if liveSubs.isEmpty {
                            Text("No active subagents").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.horizontal, 10).padding(.vertical, 10)
                        } else {
                            ForEach(Array(liveSubs.enumerated()), id: \.element.id) { idx, sub in
                                if idx > 0 { Hair() }
                                Button {
                                    let title = sub.name.isEmpty ? "Subagent" : sub.name, pTid = sessionItem?.id ?? sub.taskId
                                    _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "sub:\(sub.id)", kind: .subagent, title: title, subId: sub.id, taskId: pTid, projectSlug: projectSlug))
                                    s.openSubagentHistory(sub, parentTaskId: pTid > 0 ? pTid : nil)
                                } label: {
                                    HStack(spacing: 10) {
                                        TaskStatusIcon(sub.isOwnerWaiting ? .waiting : .running)
                                        Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                        Text(sub.isOwnerWaiting ? "Waiting" : "Running").font(Ink.metaFont(.medium)).foregroundStyle(Ink.honey).fixedSize()
                                        Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                    }.padding(.horizontal, 10).frame(minHeight: 38).contentShape(Rectangle())
                                }.buttonStyle(HandPlain()).handCursor()
                            }
                        }
                        if !dedupedSubs.isEmpty {
                            Hair()
                            let extra = max(0, dedupedSubs.count - liveSubs.count)
                            Button {
                                _ = s.replaceRightPanelTab(id: tab.id, with: RightPanelTabItem(id: "builtin:subagents", kind: .subagents, title: "Subagents", projectSlug: projectSlug))
                            } label: {
                                HStack(spacing: 6) {
                                    Text(extra > 0 ? "View more (\(extra))" : "View more").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                    Spacer()
                                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                                }.padding(.horizontal, 10).frame(minHeight: 36).contentShape(Rectangle())
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                    }
                }
            }.padding(16)
        }.scrollIndicators(.never)
    }

    @ViewBuilder private var terminalTabBody: some View {
        let cwdPath = (localBaseDir?.isEmpty == false ? localBaseDir! : s.activeCwd)
        let cwdShort = (cwdPath as NSString).abbreviatingWithTildeInPath
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text("Terminal").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                Text(cwdShort).font(mono(11)).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 4)
                if !s.termLog.isEmpty {
                    Button("Clear") { s.termLog = "" }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                        .padding(.horizontal, 7).frame(height: 22).background(Ink.bg, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                }
            }.padding(.horizontal, 12).frame(height: 40).background(Ink.card)
            Hair()
            ScrollView {
                Group {
                    if s.termLog.isEmpty { Text("Run shell commands in \(cwdShort)…").foregroundStyle(Ink.faint) }
                    else {
                        Text(TraceCraftHelpers.renderAnsiTerminalOutput(s.termLog, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir)).foregroundStyle(Ink.muted)
                            .environment(\.openURL, OpenURLAction { url in s.openHiveTarget(url.absoluteString, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir); return .handled })
                    }
                }.font(mono(12)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(14)
            }.defaultScrollAnchor(.bottom).scrollIndicators(.never).frame(maxWidth: .infinity, maxHeight: .infinity)
            Hair()
            HStack(spacing: 8) {
                Text("$").font(mono(12.5)).foregroundStyle(Ink.honey)
                TextField("Enter command…", text: $s.termInput).textFieldStyle(.plain).font(mono(12.5)).foregroundStyle(Ink.text)
                    .focused($terminalFocused).onSubmit { s.runTerminalCommand(cwd: cwdPath) }
                Button("Run") { s.runTerminalCommand(cwd: cwdPath) }.buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium))
                    .foregroundStyle(s.termInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? Ink.faint : Ink.honey)
                    .disabled(s.termInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }.padding(.horizontal, 12).padding(.vertical, 10).background(Ink.side)
        }.onAppear { terminalFocused = true }
    }

    @ViewBuilder private func fileTabBody(_ tab: RightPanelTabItem) -> some View {
        let model = s.fileModel(forTab: tab, localBaseDir: localBaseDir)
        FileViewerContentView(
            model: model, embedded: true, projectSlug: projectSlug.isEmpty ? nil : projectSlug,
            onClose: { s.closeRightPanelTab(id: tab.id) },
            onOpenLink: { href in
                let low = href.lowercased()
                if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:") {
                    if let u = URL(string: href) { NSWorkspace.shared.open(u) }; return
                }
                let dir = model.parentDir ?? localBaseDir
                if !s.openFileInRightPanel(target: href, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: dir) {
                    s.openHiveTarget(href, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: dir)
                }
            },
            onShowFilesList: { _ = s.openBuiltInTab(kind: .files, projectSlug: projectSlug) },
            onOpenBreadcrumbDir: { dir in
                _ = s.openBuiltInTab(kind: .files, projectSlug: projectSlug)
                if !dir.isEmpty { expandedFolders.insert(dir); initializedTreeSlug = projectSlug }
            },
            onQuote: onQuote
        ).id(tab.id)
    }

    private func subagentTaskId(_ sub: SubagentItem) -> Int {
        if sub.taskId > 0 { return sub.taskId }
        let raw = sub.id.trimmingCharacters(in: .whitespacesAndNewlines)
        if let n = Int(raw), n > 0 { return n }
        for p in ["task:", "task-"] where raw.hasPrefix(p) { if let n = Int(raw.dropFirst(p.count)), n > 0 { return n } }
        return 0
    }
    private func isEmptyPausedSub(_ sub: SubagentItem) -> Bool {
        sub.status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "needs" && !sub.isError && !sub.isPausedOrError
    }
    private func resolveSubagent(for tab: RightPanelTabItem) -> SubagentItem {
        let clean = tab.subId.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid: Int? = Int(clean) ?? ((clean.hasPrefix("task:") || clean.hasPrefix("task-")) ? Int(clean.dropFirst(5)) : nil)
        return dedupedSubs.first(where: { $0.id == clean || (tid != nil && tid! > 0 && $0.taskId == tid!) })
            ?? (s.inspectedSubagent.flatMap { ($0.id == clean || (tid != nil && tid! > 0 && $0.taskId == tid!)) ? $0 : nil })
            ?? SubagentItem(["id": tab.subId, "name": tab.title, "task_id": tid ?? tab.taskId, "status": "done"])
    }
    @ViewBuilder private func subagentDetailBody(_ sub: SubagentItem) -> some View {
        SubagentHistoryBody(sub: sub, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir, s: s, opened: $openedSubSteps)
        let tid = subagentTaskId(sub), replyTid = tid > 0 ? tid : (sessionItem?.id ?? 0)
        if sub.isOwnerWaiting && replyTid > 0 { SubagentWaitingReplyBar(s: s, sub: sub, taskId: replyTid) }
    }
    private func subIconBtn(_ icon: String, size: CGFloat = 13, help: String, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            Image(systemName: icon).font(.system(size: size, weight: icon == "xmark" ? .semibold : .medium)).foregroundStyle(Ink.muted).frame(width: 30, height: 30)
                .background(Ink.card, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
        }.buttonStyle(HandPlain()).handCursor().help(help)
    }
    @ViewBuilder private func subagentHeaderControls(_ sub: SubagentItem, onRefresh: @escaping () -> Void) -> some View {
        let subTid = subagentTaskId(sub)
        if sub.isOwnerWaiting && subTid > 0 {
            Button { s.openFromNotification(taskId: subTid) } label: {
                Text("Open task").font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).padding(.horizontal, 9).frame(height: 30)
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.strong))
            }.buttonStyle(HandPlain()).handCursor().help("Open task detail")
        }
        if subTid > 0 && (sub.isError || sub.isPausedOrError || sub.status == "idle" || sub.status == "needs") { subIconBtn("arrow.counterclockwise", help: "Retry subagent") { s.retrySubagent(taskId: subTid) } }
        if subTid > 0 { subIconBtn("xmark", size: 12.5, help: "Dismiss subagent") { s.dismissSubagent(taskId: subTid) } }
        subIconBtn("arrow.clockwise", help: "Refresh subagent transcript", tap: onRefresh)
    }
    @ViewBuilder private func subagentTabBody(_ tab: RightPanelTabItem) -> some View {
        let matched = resolveSubagent(for: tab)
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Text(matched.name.isEmpty ? tab.title : matched.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                Spacer()
                if matched.isWorking { Spinner(accent: true) }
                subagentHeaderControls(matched) { s.openSubagentHistory(matched, parentTaskId: tab.taskId > 0 ? tab.taskId : sessionItem?.id) }
            }.padding(.horizontal, 12).frame(height: 42).background(Ink.bg)
            Hair()
            subagentDetailBody(matched)
                .onAppear { if s.inspectedSubagent?.id != matched.id { s.openSubagentHistory(matched, parentTaskId: tab.taskId > 0 ? tab.taskId : sessionItem?.id) } }
        }.id(tab.id)
    }
    @ViewBuilder private var subagentsBody: some View {
        if let rawSub = s.inspectedSubagent {
            let sub = dedupedSubs.first(where: { $0.id == rawSub.id || (rawSub.taskId > 0 && $0.taskId == rawSub.taskId) }) ?? rawSub
            let isErr = sub.isError, isOwnerWait = sub.isOwnerWaiting, isParentWait = sub.isParentWaiting, isHarnessPause = sub.isHarnessPaused, isPaused = isEmptyPausedSub(sub)
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button { s.inspectedSubagent = nil } label: {
                        HStack(spacing: 5) { Image(systemName: "chevron.left").font(.system(size: 13, weight: .semibold)); Text("Subagents").font(Ink.metaFont(.medium)) }.foregroundStyle(Ink.muted).frame(minHeight: 30).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer(minLength: 4)
                    if sub.isWorking { Spinner(accent: true) }
                    if isErr { Tag(text: "Stopped with error", color: Ink.alert, fill: Ink.alertBg).fixedSize() }
                    else if isOwnerWait { Tag(text: "Waiting for your input", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                    else if isParentWait { Tag(text: "Waiting on lead", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    else if isHarnessPause { Tag(text: "Paused by check", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    else if isPaused { Tag(text: "Paused", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    subagentHeaderControls(sub) { s.refreshInspectedSubagent() }
                }.padding(.horizontal, 12).frame(height: 42).background(Ink.card)
                Hair()
                HStack(spacing: 6) {
                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer()
                    let modelMeta = [sub.model, sub.effort].filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: ", ")
                    if !modelMeta.isEmpty { Text(modelMeta).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1) }
                }.padding(.horizontal, 14).padding(.vertical, 8).background(Ink.bg)
                Hair()
                subagentDetailBody(sub)
            }
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Subagents").font(Ink.subheadFont).foregroundStyle(Ink.text); Spacer()
                        Text(activeSubs.isEmpty ? "\(dedupedSubs.count) total" : "\(activeSubs.count) running, \(dedupedSubs.count) total").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                    }
                    if !pausedSubs.isEmpty {
                        let fallbackIds = pausedSubs.map(\.taskId)
                        HStack(spacing: 8) {
                            Button { s.resumePausedSubagents(parentTaskId: sessionItem?.id ?? 0, fallbackSubIds: fallbackIds) } label: {
                                Text("Resume paused (\(pausedSubs.count))").font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(Ink.text).padding(.horizontal, 10).frame(height: 26)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                            }.buttonStyle(HandPlain()).handCursor()
                            Button { s.dismissPausedSubagents(parentTaskId: sessionItem?.id ?? 0, fallbackSubIds: fallbackIds) } label: {
                                Text("Dismiss paused").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 26)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6)).overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                            }.buttonStyle(HandPlain()).handCursor()
                            Spacer()
                        }
                    }
                    if dedupedSubs.isEmpty {
                        Text("No subagents in this session yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 8)
                    } else {
                        VStack(spacing: 0) { ForEach(Array(dedupedSubs.enumerated()), id: \.element.id) { idx, sub in if idx > 0 { Hair() }; rightPanelSubagentRow(sub) } }
                    }
                }.padding(14)
            }.scrollIndicators(.never)
        }
    }

    private func rightPanelSubagentRow(_ sub: SubagentItem) -> some View {
        let isErr = sub.isError, isOwnerWait = sub.isOwnerWaiting, isParentWait = sub.isParentWaiting, isHarnessPause = sub.isHarnessPaused, isPaused = isEmptyPausedSub(sub)
        let canAct = (sub.isPausedOrError || isPaused) && sub.taskId > 0
        let rightText = isErr ? "Stopped with error" : (isOwnerWait ? "Waiting for your input" : (isParentWait ? "Waiting on lead" : (isHarnessPause ? "Paused by check" : (isPaused ? "Paused" : (sub.isWorking ? "Running" : (sub.updated > 0 ? IdeStore.ago(s.now, sub.updated) : "Done"))))))
        let subGlyph: TaskStatusGlyph = isErr ? .error : (isOwnerWait ? .waiting : (sub.isWorking ? .running : ((isParentWait || isHarnessPause || isPaused) ? .dependency : .readDone)))
        let textColor: Color = isErr ? Ink.alert : (isOwnerWait ? Ink.warn : (sub.isWorking ? Ink.honey : ((isParentWait || isHarnessPause || isPaused) ? Ink.muted : Ink.faint)))
        return VStack(alignment: .leading, spacing: 6) {
            Button { _ = s.openSubagentTab(subId: sub.id, title: sub.name.isEmpty ? "Subagent" : sub.name, taskId: sessionItem?.id ?? sub.taskId, projectSlug: projectSlug) } label: {
                HStack(spacing: 8) {
                    TaskStatusIcon(subGlyph)
                    Text(sub.name.isEmpty ? "Subagent" : sub.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    Text(rightText).font(Ink.metaFont(.medium).monospacedDigit()).foregroundStyle(textColor).fixedSize()
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                }.contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if canAct {
                HStack(spacing: 6) {
                    Button { s.retrySubagent(taskId: sub.taskId) } label: { Text("Resume").font(Ink.metaFont(.medium)).foregroundStyle(Ink.text).padding(.horizontal, 8).frame(height: 22).background(Ink.card, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.strong)) }.buttonStyle(HandPlain()).handCursor()
                    Button { s.dismissSubagent(taskId: sub.taskId) } label: { Text("Dismiss").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 22).background(Ink.card, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line)) }.buttonStyle(HandPlain()).handCursor()
                    Spacer()
                }.padding(.leading, 22)
            }
        }.padding(.horizontal, 12).padding(.vertical, 10)
    }

    @ViewBuilder private var filesBody: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text("Project files").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text); Spacer(minLength: 4)
                Button { s.rightPanelQuickOpen = true } label: {
                    Text("⌘P").font(mono(11)).foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 30)
                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                }.buttonStyle(HandPlain()).handCursor().help("Quick open file (⌘P)")
                if !projectSlug.isEmpty {
                    Button { s.fetchProjectFiles(slug: projectSlug, force: true) } label: {
                        Image(systemName: "arrow.clockwise").font(.system(size: 13, weight: .medium)).foregroundStyle(Ink.muted).frame(width: 30, height: 30)
                            .background(Ink.bg, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Refresh project files")
                }
            }.padding(.horizontal, 12).frame(height: 42).background(Ink.card)
            Hair()
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Ink.faint)
                TextField("Filter files…", text: $fileFilter).textFieldStyle(.plain).font(Ink.metaFont).foregroundStyle(Ink.text)
                if !fileFilter.isEmpty { Button { fileFilter = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()).handCursor() }
            }.padding(.horizontal, 10).frame(height: 30).background(Ink.side)
            Hair()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    let mentioned = filteredMentionedFiles, treeFiles = filteredTreeFiles, q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines)
                    let treeNodes = ProjectFileTreeBuilder.buildTree(from: treeFiles, baseDir: localBaseDir)
                    let effectiveExpanded = initializedTreeSlug == projectSlug ? expandedFolders : ProjectFileTreeBuilder.defaultExpandedFolders(for: treeNodes)
                    let treeRows = ProjectFileTreeBuilder.flatten(nodes: treeNodes, expanded: effectiveExpanded, forceExpandAll: !q.isEmpty)
                    if s.rightPanelLoadingFiles && treeFiles.isEmpty && mentioned.isEmpty {
                        HStack(spacing: 8) { Spinner(); Text("Loading project files…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(16)
                    } else if treeRows.isEmpty && mentioned.isEmpty {
                        Text("No project or mentioned files found yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(14)
                    } else {
                        if !mentioned.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack { Text(scopedServerArtifacts.isEmpty ? "Mentioned in session" : "Artifacts & deliverables").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Spacer(); Text("\(mentioned.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }.padding(.horizontal, 2)
                                FlatHairlineList { ForEach(Array(mentioned.prefix(32).enumerated()), id: \.element.id) { idx, file in if idx > 0 { Hair() }; fileRowButton(file, depth: 0, showSubtitle: !file.taskTitle.isEmpty || (file.path != file.name && !file.path.lowercased().hasPrefix("/api/files/"))) } }
                            }
                        }
                        if !treeRows.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                if !mentioned.isEmpty { HStack { Text("Project files").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted); Spacer(); Text("\(treeFiles.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }.padding(.horizontal, 2) }
                                LazyFlatHairlineList {
                                    ForEach(Array(treeRows.prefix(240).enumerated()), id: \.element.id) { idx, row in
                                        if idx > 0 { Hair() }
                                        if row.node.isFolder { folderRowButton(row, seedExpanded: effectiveExpanded) }
                                        else if let file = row.node.file { fileRowButton(file, depth: row.depth, showSubtitle: false, inTree: true) }
                                    }
                                }
                            }
                        }
                    }
                }.padding(12)
            }.scrollIndicators(.never)
        }
    }

    private func folderRowButton(_ row: ProjectFileTreeRow, seedExpanded: Set<String>) -> some View {
        Button {
            if initializedTreeSlug != projectSlug { expandedFolders = seedExpanded; initializedTreeSlug = projectSlug }
            if expandedFolders.contains(row.node.folderPath) { expandedFolders.remove(row.node.folderPath) } else { expandedFolders.insert(row.node.folderPath) }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(row.isExpanded ? 90 : 0)).frame(width: 10)
                Image(systemName: row.isExpanded ? "folder.fill" : "folder").font(.system(size: 12)).foregroundStyle(Ink.muted).frame(width: 15)
                Text(row.node.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle).frame(maxWidth: .infinity, alignment: .leading)
                Text("\(row.node.fileCount)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize()
            }.padding(.leading, 10 + CGFloat(row.depth) * 14).padding(.trailing, 12).padding(.vertical, 7).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(row.node.folderPath)
    }

    private func fileRowButton(_ file: ProjectFileEntry, depth: Int, showSubtitle: Bool, inTree: Bool = false) -> some View {
        let sub = !file.taskTitle.isEmpty ? CalmRailModel.cleanTitle(file.taskTitle) : file.path
        return Button { _ = s.openFileInRightPanel(target: file.path, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir, title: file.name) } label: {
            HStack(spacing: 7) {
                FileTypeIcon(path: file.iconHint)
                VStack(alignment: .leading, spacing: 1) {
                    Text(file.name).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
                    if showSubtitle && !sub.isEmpty { Text(sub).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle) }
                }.frame(maxWidth: .infinity, alignment: .leading)
                if file.size > 0 { Text(FileViewerTarget.formatBytes(file.size)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
                else if file.modified > 0 { Text(IdeStore.ago(s.now, file.modified)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize() }
                else if file.isMentioned && !showSubtitle { Text("Session").font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize() }
            }.padding(.leading, (inTree ? 24 : 12) + CGFloat(depth) * 14).padding(.trailing, 12).padding(.vertical, 7).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(file.path)
    }
}
