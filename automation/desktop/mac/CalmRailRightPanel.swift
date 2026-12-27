import AppKit
import Foundation
import SwiftUI

struct ProjectFileEntry: Identifiable, Equatable {
    var id: String { path.lowercased() }
    let path: String
    let name: String
    let ext: String
    let size: Int
    let isMarkdown: Bool
    let isMentioned: Bool

    init(path: String, name: String? = nil, size: Int = 0, isMentioned: Bool = false) {
        self.path = path
        let nm = (name?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? (path as NSString).lastPathComponent
        self.name = nm.isEmpty ? path : nm
        self.ext = (self.name as NSString).pathExtension.lowercased()
        self.size = size
        self.isMarkdown = ["md", "markdown", "mdx"].contains(self.ext)
        self.isMentioned = isMentioned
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
                let (kids, cnt) = f.buildChildren()
                guard cnt > 0 else { continue }
                total += cnt
                out.append(ProjectFileTreeNode(id: "dir:\(f.path.lowercased())", name: f.name, isFolder: true, folderPath: f.path, file: nil, fileCount: cnt, children: kids))
            }
            for entry in files.sorted(by: { $0.name.lowercased() < $1.name.lowercased() }) {
                total += 1
                out.append(ProjectFileTreeNode(id: "file:\(entry.id)", name: entry.name, isFolder: false, folderPath: "", file: entry, fileCount: 1, children: []))
            }
            return (out, total)
        }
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
            guard seen.insert(entry.id).inserted else { continue }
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
    func openFileInRightPanel(target raw: String, projectSlug: String? = nil, baseDir: String? = nil) -> Bool {
        let activeSlug: String? = {
            if let ps = projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines), !ps.isEmpty { return ps }
            if let t = task {
                let c = CalmRailModel.canonicalProjectSlug(t.project, projects: projects)
                return c.isEmpty ? nil : c
            }
            return nil
        }()
        let effBaseDir: String? = {
            if let bd = baseDir?.trimmingCharacters(in: .whitespacesAndNewlines), !bd.isEmpty { return bd }
            return activeSlug.flatMap { resolvedProjectBaseDir(slug: $0) }
        }()
        guard let parsed = FileViewerTarget.parse(raw, baseDir: effBaseDir, projectSlug: activeSlug) else { return false }
        if parsed.kind == .image {
            ImageLightboxPanel.shared.openSource(parsed.isServerApiFile ? parsed.path : parsed.raw)
            return true
        }
        rightPanelOpen = true
        rightPanelTab = .files
        rightPanelShowFilesList = false
        rightPanelFileModel.load(
            target: parsed,
            pushHistory: rightPanelFileModel.target != nil,
            projectSlug: activeSlug ?? parsed.projectSlug,
            baseDir: effBaseDir ?? parsed.baseDir
        )
        return true
    }

    func fetchProjectFiles(slug rawSlug: String, force: Bool = false) {
        let slug = CalmRailModel.canonicalProjectSlug(rawSlug, projects: projects)
        guard !slug.isEmpty else {
            rightPanelProjectFiles = []
            rightPanelFilesSlug = ""
            return
        }
        if !force && rightPanelFilesSlug == slug && !rightPanelProjectFiles.isEmpty { return }
        if rightPanelLoadingFiles && rightPanelFilesSlug == slug { return }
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
                    let entry = ProjectFileEntry(path: p, name: nm, size: sz)
                    if seen.insert(entry.id).inserted { parsed.append(entry) }
                }
            }
            parsed.sort { a, b in
                if a.isMarkdown != b.isMarkdown { return a.isMarkdown }
                return a.path.lowercased() < b.path.lowercased()
            }
            rightPanelProjectFiles = parsed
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

struct CalmRailRightPanel: View {
    @ObservedObject var s: IdeStore
    let projectSlug: String
    let localBaseDir: String?
    let sessionItem: TaskItem?
    let sessionTasks: [TaskItem]
    let sortedSubs: [SubagentItem]
    let onPickElement: (WorkspaceElementRef) -> Void
    let onClose: () -> Void

    @State private var openedSubSteps: Set<Int> = []
    @State private var fileFilter = ""
    @State private var expandedFolders: Set<String> = []
    @State private var initializedTreeSlug = ""

    private var ownerWaitingSubs: [SubagentItem] { sortedSubs.filter(\.isOwnerWaiting) }
    private var activeSubs: [SubagentItem] { sortedSubs.filter(\.isWorking) }
    private var pausedSubs: [SubagentItem] { sortedSubs.filter { $0.isPausedOrError && $0.taskId > 0 } }

    private var subagentsTabLabel: String {
        if !ownerWaitingSubs.isEmpty { return "Waiting (\(ownerWaitingSubs.count))" }
        if !activeSubs.isEmpty { return "Subagents (\(activeSubs.count))" }
        if !sortedSubs.isEmpty { return "Subagents (\(sortedSubs.count))" }
        return "Subagents"
    }

    private var mentionedFiles: [ProjectFileEntry] {
        var texts: [String] = []
        for t in sessionTasks.prefix(30) {
            if !t.outcome.isEmpty { texts.append(t.outcome) }
            if !t.progress.isEmpty { texts.append(t.progress) }
            if !t.quote.isEmpty { texts.append(t.quote) }
            if let det = s.taskOutcomes[t.id] {
                if !det.outcome.isEmpty { texts.append(det.outcome) }
                if !det.quote.isEmpty { texts.append(det.quote) }
            }
        }
        return FileMentionLinker.extractMentionedPaths(from: texts).map {
            ProjectFileEntry(path: $0, isMentioned: true)
        }
    }

    private var filteredMentionedFiles: [ProjectFileEntry] {
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return mentionedFiles }
        return mentionedFiles.filter { $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q) }
    }

    private var filteredTreeFiles: [ProjectFileEntry] {
        let mentionedIds = Set(mentionedFiles.map(\.id))
        var seen: Set<String> = []
        var out: [ProjectFileEntry] = []
        for f in s.rightPanelProjectFiles {
            let entry = mentionedIds.contains(f.id) ? ProjectFileEntry(path: f.path, name: f.name, size: f.size, isMentioned: true) : f
            if seen.insert(entry.id).inserted { out.append(entry) }
        }
        for f in mentionedFiles where seen.insert(f.id).inserted { out.append(f) }
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return q.isEmpty ? out : out.filter { $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q) }
    }

    var body: some View {
        VStack(spacing: 0) {
            panelHeader
            Hair()
            switch s.rightPanelTab {
            case .subagents:
                subagentsBody
            case .files:
                filesBody
            case .browser:
                ProjectBrowserPanel(
                    s: s,
                    projectSlug: projectSlug,
                    sessionTasks: sessionTasks,
                    onPickElement: onPickElement
                )
            }
        }
        .background(Ink.bg)
        .onAppear {
            if !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
        }
        .onChange(of: projectSlug) { _, next in
            fileFilter = ""
            expandedFolders = []
            initializedTreeSlug = ""
            if !next.isEmpty { s.fetchProjectFiles(slug: next) }
            else { s.rightPanelProjectFiles = []; s.rightPanelFilesSlug = "" }
        }
        .onChange(of: s.rightPanelTab) { _, next in
            if next == .files && !projectSlug.isEmpty {
                s.fetchProjectFiles(slug: projectSlug)
            }
        }
    }

    private var panelHeader: some View {
        HStack(spacing: 6) {
            HStack(spacing: 2) {
                panelTab(subagentsTabLabel, on: s.rightPanelTab == .subagents) {
                    s.rightPanelTab = .subagents
                }
                panelTab("Files", on: s.rightPanelTab == .files) {
                    s.rightPanelTab = .files
                    if !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
                }
                panelTab("Browser", on: s.rightPanelTab == .browser) {
                    s.rightPanelTab = .browser
                }
            }.padding(3).background(Ink.card, in: Capsule())
            Spacer(minLength: 4)
            Button(action: onClose) {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Ink.muted)
                    .frame(width: 26, height: 26)
                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
            }.buttonStyle(HandPlain()).handCursor().help("Close right panel")
        }
        .padding(.horizontal, 12)
        .frame(height: 48)
        .background(Ink.side)
    }

    private func panelTab(_ title: String, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(Ink.metaFont(.medium))
                .foregroundStyle(on ? Ink.text : Ink.muted)
                .lineLimit(1)
                .padding(.horizontal, 9)
                .frame(height: 24)
                .background(on ? Ink.on : Color.clear, in: Capsule())
                .contentShape(Capsule())
        }.buttonStyle(HandPlain()).handCursor().fixedSize()
    }

    @ViewBuilder private var subagentsBody: some View {
        if let rawSub = s.inspectedSubagent {
            let sub = sortedSubs.first(where: { $0.id == rawSub.id }) ?? rawSub
            let isErr = sub.isError
            let isOwnerWait = sub.isOwnerWaiting
            let isParentWait = sub.isParentWaiting
            let isHarnessPause = sub.isHarnessPaused
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button { s.inspectedSubagent = nil } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                            Text("Subagents").font(Ink.metaFont(.medium))
                        }.foregroundStyle(Ink.muted).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer(minLength: 4)
                    if sub.isWorking { Spinner(accent: true) }
                    if isErr { Tag(text: "Stopped with error", color: Ink.alert, fill: Ink.alertBg).fixedSize() }
                    else if isOwnerWait { Tag(text: "Waiting for your input", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                    else if isParentWait { Tag(text: "Waiting on parent agent", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    else if isHarnessPause { Tag(text: "Paused by check", color: Ink.muted, fill: Ink.hover).fixedSize() }
                    Button { s.refreshInspectedSubagent() } label: {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11))
                            .foregroundStyle(Ink.muted)
                            .frame(width: 24, height: 24)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor().help("Refresh subagent transcript")
                }
                .padding(.horizontal, 12).frame(height: 40)
                .background(Ink.card)
                Hair()
                HStack(spacing: 6) {
                    Text(sub.name.isEmpty ? "Subagent" : sub.name)
                        .font(Ink.bodyFont(.medium))
                        .foregroundStyle(Ink.text)
                        .lineLimit(1)
                    Spacer()
                    let modelMeta = [sub.model, sub.effort].filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: ", ")
                    if !modelMeta.isEmpty {
                        Text(modelMeta).font(Ink.metaFont).foregroundStyle(Ink.faint).lineLimit(1)
                    }
                }
                .padding(.horizontal, 14).padding(.vertical, 8)
                .background(Ink.bg)
                Hair()
                SubagentHistoryBody(sub: sub, s: s, opened: $openedSubSteps)
            }
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text("Subagents").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Spacer()
                        Text(activeSubs.isEmpty ? "\(sortedSubs.count) total" : "\(activeSubs.count) running, \(sortedSubs.count) total")
                            .font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                    }
                    if !pausedSubs.isEmpty {
                        let fallbackIds = pausedSubs.map(\.taskId)
                        HStack(spacing: 8) {
                            Button {
                                s.resumePausedSubagents(parentTaskId: sessionItem?.id ?? 0, fallbackSubIds: fallbackIds)
                            } label: {
                                Text("Resume paused (\(pausedSubs.count))")
                                    .font(Ink.metaFont(.medium).monospacedDigit())
                                    .foregroundStyle(Ink.text)
                                    .padding(.horizontal, 10).frame(height: 26)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.strong))
                            }.buttonStyle(HandPlain()).handCursor()
                            Button {
                                s.dismissPausedSubagents(parentTaskId: sessionItem?.id ?? 0, fallbackSubIds: fallbackIds)
                            } label: {
                                Text("Dismiss paused")
                                    .font(Ink.metaFont(.medium))
                                    .foregroundStyle(Ink.muted)
                                    .padding(.horizontal, 10).frame(height: 26)
                                    .background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                            }.buttonStyle(HandPlain()).handCursor()
                            Spacer()
                        }
                    }
                    if sortedSubs.isEmpty {
                        Card {
                            Text("No subagents in this session yet.")
                                .font(Ink.bodyFont).foregroundStyle(Ink.faint)
                                .padding(14)
                        }
                    } else {
                        Card {
                            ForEach(Array(sortedSubs.enumerated()), id: \.element.id) { idx, sub in
                                if idx > 0 { Hair() }
                                rightPanelSubagentRow(sub)
                            }
                        }
                    }
                }.padding(14)
            }.scrollIndicators(.never)
        }
    }

    private func rightPanelSubagentRow(_ sub: SubagentItem) -> some View {
        let isErr = sub.isError
        let isOwnerWait = sub.isOwnerWaiting
        let isParentWait = sub.isParentWaiting
        let isHarnessPause = sub.isHarnessPaused
        let canAct = sub.isPausedOrError && sub.taskId > 0
        let rightText = isErr ? "Stopped with error"
            : (isOwnerWait ? "Waiting for your input"
               : (isParentWait ? "Waiting on parent agent"
                  : (isHarnessPause ? "Paused by check"
                     : (sub.isWorking ? "Running" : (sub.updated > 0 ? IdeStore.ago(s.now, sub.updated) : "Done")))))
        let subGlyph: TaskStatusGlyph = isErr ? .error : (isOwnerWait ? .waiting : (sub.isWorking ? .running : ((isParentWait || isHarnessPause) ? .dependency : .readDone)))
        let textColor: Color = isErr ? Ink.alert : (isOwnerWait ? Ink.warn : (sub.isWorking ? Ink.honey : ((isParentWait || isHarnessPause) ? Ink.muted : Ink.faint)))
        return VStack(alignment: .leading, spacing: 6) {
            Button {
                s.openSubagentHistory(sub, parentTaskId: sessionItem?.id)
            } label: {
                HStack(spacing: 8) {
                    TaskStatusIcon(subGlyph)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(sub.name.isEmpty ? "Subagent" : sub.name)
                            .font(Ink.bodyFont(.medium))
                            .foregroundStyle(Ink.text)
                            .lineLimit(1)
                        if !sub.liveLine.isEmpty {
                            Text(sub.liveLine)
                                .font(Ink.metaFont)
                                .foregroundStyle(Ink.faint)
                                .lineLimit(1)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                    Text(rightText)
                        .font(Ink.metaFont(.medium).monospacedDigit())
                        .foregroundStyle(textColor)
                        .fixedSize()
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
                }
                .contentShape(Rectangle())
            }.buttonStyle(HandPlain()).handCursor()
            if canAct {
                HStack(spacing: 6) {
                    Button { s.retrySubagent(taskId: sub.taskId) } label: {
                        Text("Resume")
                            .font(Ink.metaFont(.medium))
                            .foregroundStyle(Ink.text)
                            .padding(.horizontal, 8).frame(height: 22)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 5))
                            .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.strong))
                    }.buttonStyle(HandPlain()).handCursor()
                    Button { s.dismissSubagent(taskId: sub.taskId) } label: {
                        Text("Dismiss")
                            .font(Ink.metaFont(.medium))
                            .foregroundStyle(Ink.muted)
                            .padding(.horizontal, 8).frame(height: 22)
                            .background(Ink.card, in: RoundedRectangle(cornerRadius: 5))
                            .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer()
                }
                .padding(.leading, 22)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
    }

    @ViewBuilder private var filesBody: some View {
        if s.rightPanelFileModel.target != nil && !s.rightPanelShowFilesList {
            FileViewerContentView(
                model: s.rightPanelFileModel,
                embedded: true,
                projectSlug: projectSlug.isEmpty ? nil : projectSlug,
                onClose: { s.rightPanelShowFilesList = true },
                onOpenLink: { href in
                    let low = href.lowercased()
                    if low.hasPrefix("http://") || low.hasPrefix("https://") || low.hasPrefix("mailto:") {
                        if let u = URL(string: href) { NSWorkspace.shared.open(u) }
                        return
                    }
                    let dir = s.rightPanelFileModel.parentDir ?? localBaseDir
                    if !s.openFileInRightPanel(target: href, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: dir) {
                        s.openHiveTarget(href, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: dir)
                    }
                },
                onShowFilesList: {
                    s.rightPanelShowFilesList = true
                    if !projectSlug.isEmpty { s.fetchProjectFiles(slug: projectSlug) }
                }
            )
        } else {
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    if let cur = s.rightPanelFileModel.target {
                        Button { s.rightPanelShowFilesList = false } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "chevron.left").font(.system(size: 10.5, weight: .semibold))
                                Text(cur.name).font(Ink.metaFont(.medium)).lineLimit(1)
                            }.foregroundStyle(Ink.link)
                        }.buttonStyle(HandPlain()).handCursor()
                    } else {
                        Text("Project files").font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text)
                    }
                    Spacer(minLength: 4)
                    if !projectSlug.isEmpty {
                        Button { s.fetchProjectFiles(slug: projectSlug, force: true) } label: {
                            Image(systemName: "arrow.clockwise")
                                .font(.system(size: 11))
                                .foregroundStyle(Ink.muted)
                                .frame(width: 24, height: 24)
                                .background(Ink.bg, in: RoundedRectangle(cornerRadius: 6))
                                .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Ink.line))
                        }.buttonStyle(HandPlain()).handCursor().help("Refresh project files")
                    }
                }
                .padding(.horizontal, 12).frame(height: 40)
                .background(Ink.card)
                Hair()
                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Ink.faint)
                    TextField("Filter files…", text: $fileFilter)
                        .textFieldStyle(.plain)
                        .font(Ink.metaFont)
                        .foregroundStyle(Ink.text)
                    if !fileFilter.isEmpty {
                        Button { fileFilter = "" } label: {
                            Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Ink.faint)
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                }
                .padding(.horizontal, 10).frame(height: 30)
                .background(Ink.side)
                Hair()
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        let mentioned = filteredMentionedFiles
                        let treeFiles = filteredTreeFiles
                        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines)
                        let treeNodes = ProjectFileTreeBuilder.buildTree(from: treeFiles, baseDir: localBaseDir)
                        let effectiveExpanded = initializedTreeSlug == projectSlug ? expandedFolders : ProjectFileTreeBuilder.defaultExpandedFolders(for: treeNodes)
                        let treeRows = ProjectFileTreeBuilder.flatten(nodes: treeNodes, expanded: effectiveExpanded, forceExpandAll: !q.isEmpty)
                        if s.rightPanelLoadingFiles && treeFiles.isEmpty && mentioned.isEmpty {
                            HStack(spacing: 8) {
                                Spinner()
                                Text("Loading project files…").font(Ink.metaFont).foregroundStyle(Ink.faint)
                            }.padding(16)
                        } else if treeRows.isEmpty && mentioned.isEmpty {
                            Text("No project or mentioned files found yet.")
                                .font(Ink.bodyFont).foregroundStyle(Ink.faint)
                                .padding(14)
                        } else {
                            if !mentioned.isEmpty {
                                VStack(alignment: .leading, spacing: 6) {
                                    HStack {
                                        Text("Mentioned in session").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                        Spacer()
                                        Text("\(mentioned.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                    }.padding(.horizontal, 2)
                                    Card {
                                        ForEach(Array(mentioned.prefix(24).enumerated()), id: \.element.id) { idx, file in
                                            if idx > 0 { Hair() }
                                            fileRowButton(file, depth: 0, showSubtitle: file.path != file.name)
                                        }
                                    }
                                }
                            }
                            if !treeRows.isEmpty {
                                VStack(alignment: .leading, spacing: 6) {
                                    if !mentioned.isEmpty {
                                        HStack {
                                            Text("Project files").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted)
                                            Spacer()
                                            Text("\(treeFiles.count)").font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint)
                                        }.padding(.horizontal, 2)
                                    }
                                    LazyCard {
                                        ForEach(Array(treeRows.prefix(240).enumerated()), id: \.element.id) { idx, row in
                                            if idx > 0 { Hair() }
                                            if row.node.isFolder {
                                                folderRowButton(row, seedExpanded: effectiveExpanded)
                                            } else if let file = row.node.file {
                                                fileRowButton(file, depth: row.depth, showSubtitle: false)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }.padding(12)
                }.scrollIndicators(.never)
            }
        }
    }

    private func folderRowButton(_ row: ProjectFileTreeRow, seedExpanded: Set<String>) -> some View {
        Button {
            if initializedTreeSlug != projectSlug {
                expandedFolders = seedExpanded
                initializedTreeSlug = projectSlug
            }
            if expandedFolders.contains(row.node.folderPath) {
                expandedFolders.remove(row.node.folderPath)
            } else {
                expandedFolders.insert(row.node.folderPath)
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(Ink.faint)
                    .rotationEffect(.degrees(row.isExpanded ? 90 : 0))
                    .frame(width: 10)
                Image(systemName: row.isExpanded ? "folder.fill" : "folder")
                    .font(.system(size: 12))
                    .foregroundStyle(Ink.muted)
                    .frame(width: 15)
                Text(row.node.name)
                    .font(Ink.bodyFont(.medium))
                    .foregroundStyle(Ink.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text("\(row.node.fileCount)")
                    .font(Ink.metaFont.monospacedDigit())
                    .foregroundStyle(Ink.faint)
                    .fixedSize()
            }
            .padding(.leading, 10 + CGFloat(row.depth) * 14)
            .padding(.trailing, 12)
            .padding(.vertical, 7)
            .contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(row.node.folderPath)
    }

    private func fileRowButton(_ file: ProjectFileEntry, depth: Int, showSubtitle: Bool) -> some View {
        Button {
            _ = s.openFileInRightPanel(
                target: file.path,
                projectSlug: projectSlug.isEmpty ? nil : projectSlug,
                baseDir: localBaseDir
            )
        } label: {
            HStack(spacing: 7) {
                Image(systemName: file.isMarkdown ? "doc.richtext" : "doc.text")
                    .font(.system(size: 12))
                    .foregroundStyle(file.isMarkdown ? Ink.honey : Ink.muted)
                    .frame(width: 15)
                VStack(alignment: .leading, spacing: 1) {
                    Text(file.name)
                        .font(Ink.bodyFont(.medium))
                        .foregroundStyle(Ink.text)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if showSubtitle {
                        Text(file.path)
                            .font(Ink.metaFont)
                            .foregroundStyle(Ink.faint)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
                if file.isMentioned && !showSubtitle {
                    Text("Session").font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize()
                } else if file.size > 0 {
                    Text(FileViewerTarget.formatBytes(file.size)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize()
                }
            }
            .padding(.leading, (showSubtitle ? 12 : 24) + CGFloat(depth) * 14)
            .padding(.trailing, 12)
            .padding(.vertical, 7)
            .contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor().help(file.path)
    }
}
