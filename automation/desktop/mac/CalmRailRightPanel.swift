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

    private var activeSubs: [SubagentItem] { sortedSubs.filter(\.isWorking) }

    private var subagentsTabLabel: String {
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

    private var combinedFiles: [ProjectFileEntry] {
        var seen: Set<String> = []
        var out: [ProjectFileEntry] = []
        for f in mentionedFiles where seen.insert(f.id).inserted { out.append(f) }
        for f in s.rightPanelProjectFiles where seen.insert(f.id).inserted { out.append(f) }
        let q = fileFilter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = q.isEmpty ? out : out.filter { $0.name.lowercased().contains(q) || $0.path.lowercased().contains(q) }
        return filtered.sorted { a, b in
            if a.isMarkdown != b.isMarkdown { return a.isMarkdown }
            if a.isMentioned != b.isMentioned { return a.isMentioned }
            return a.path.lowercased() < b.path.lowercased()
        }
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
            let isErr = sub.status == "error" || sub.status == "failed"
            let isWait = !isErr && sub.status == "needs"
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button { s.inspectedSubagent = nil } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                            Text("Subagents").font(Ink.metaFont(.medium))
                        }.foregroundStyle(Ink.muted).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    Spacer(minLength: 4)
                    if sub.isWorking { Spinner() }
                    if isErr { Tag(text: "Error", color: Ink.alert, fill: Ink.alertBg).fixedSize() }
                    else if isWait { Tag(text: "Waiting", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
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
        let isErr = sub.status == "error" || sub.status == "failed"
        let isWait = !isErr && sub.status == "needs"
        let rightText = isErr ? "Error" : (isWait ? "Waiting" : (sub.isWorking ? "Running" : (sub.updated > 0 ? IdeStore.ago(s.now, sub.updated) : "Done")))
        return Button {
            s.openSubagentHistory(sub, parentTaskId: sessionItem?.id)
        } label: {
            HStack(spacing: 8) {
                if sub.isWorking { Spinner() }
                else { Circle().fill(isErr ? Ink.alert : (isWait ? Ink.honey : Ink.strong)).frame(width: 6, height: 6) }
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
                    .foregroundStyle(isErr ? Ink.alert : (isWait || sub.isWorking ? Ink.honey : Ink.faint))
                    .fixedSize()
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Ink.faint)
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor()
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
                        let list = combinedFiles
                        if s.rightPanelLoadingFiles && list.isEmpty {
                            HStack(spacing: 8) {
                                Spinner()
                                Text("Loading project files…").font(Ink.metaFont).foregroundStyle(Ink.faint)
                            }.padding(16)
                        } else if list.isEmpty {
                            Text("No project or mentioned files found yet.")
                                .font(Ink.bodyFont).foregroundStyle(Ink.faint)
                                .padding(14)
                        } else {
                            Card {
                                ForEach(Array(list.prefix(120).enumerated()), id: \.element.id) { idx, file in
                                    if idx > 0 { Hair() }
                                    Button {
                                        _ = s.openFileInRightPanel(
                                            target: file.path,
                                            projectSlug: projectSlug.isEmpty ? nil : projectSlug,
                                            baseDir: localBaseDir
                                        )
                                    } label: {
                                        HStack(spacing: 8) {
                                            Image(systemName: file.isMarkdown ? "doc.richtext" : "doc.text")
                                                .font(.system(size: 12))
                                                .foregroundStyle(file.isMarkdown ? Ink.honey : Ink.muted)
                                                .frame(width: 16)
                                            VStack(alignment: .leading, spacing: 1) {
                                                Text(file.name)
                                                    .font(Ink.bodyFont(.medium))
                                                    .foregroundStyle(Ink.text)
                                                    .lineLimit(1)
                                                    .truncationMode(.middle)
                                                if file.path != file.name {
                                                    Text(file.path)
                                                        .font(Ink.metaFont)
                                                        .foregroundStyle(Ink.faint)
                                                        .lineLimit(1)
                                                        .truncationMode(.middle)
                                                }
                                            }.frame(maxWidth: .infinity, alignment: .leading)
                                            if file.isMentioned {
                                                Text("Session").font(Ink.metaFont).foregroundStyle(Ink.faint).fixedSize()
                                            } else if file.size > 0 {
                                                Text(FileViewerTarget.formatBytes(file.size)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint).fixedSize()
                                            }
                                        }
                                        .padding(.horizontal, 12).padding(.vertical, 8)
                                        .contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor().help(file.path)
                                }
                            }
                        }
                    }.padding(12)
                }.scrollIndicators(.never)
            }
        }
    }
}
