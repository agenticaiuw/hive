import Foundation
import SwiftUI

enum RightPanelTabKind: String, Codable, Equatable, CaseIterable { case empty, files, file, terminal, changes, subagents, subagent, browser }

struct RightPanelTabItem: Identifiable, Equatable, Codable {
    let id: String
    var kind: RightPanelTabKind
    var title: String
    var closable: Bool
    var target: String
    var url: String
    var subId: String
    var taskId: Int
    var projectSlug: String

    init(id: String = UUID().uuidString, kind: RightPanelTabKind, title: String, closable: Bool = true,
         target: String = "", url: String = "", subId: String = "", taskId: Int = 0, projectSlug: String = "") {
        self.id = id; self.kind = kind; self.title = title; self.closable = closable
        self.target = target; self.url = url; self.subId = subId; self.taskId = taskId; self.projectSlug = projectSlug
    }

    var legacyTab: IdeStore.RightPanelTab {
        switch kind {
        case .empty, .files, .file: return .files
        case .terminal: return .terminal
        case .changes: return .changes
        case .subagents, .subagent: return .subagents
        case .browser: return .browser
        }
    }
}

extension IdeStore {
    static func normalizedRightPanelScope(_ raw: String) -> String {
        let c = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return c.isEmpty ? "global" : c
    }
    static func rightPanelTabsStorageKey(for scope: String) -> String { "hive.rightPanelTabs.\(normalizedRightPanelScope(scope))" }
    static func rightPanelActiveTabStorageKey(for scope: String) -> String { "hive.rightPanelActiveTab.\(normalizedRightPanelScope(scope))" }
    static func defaultRightPanelTabs(projectSlug: String = "") -> [RightPanelTabItem] {
        [RightPanelTabItem(id: "empty:1", kind: .empty, title: "New Tab", closable: true, projectSlug: projectSlug)]
    }
    func requestWorkspaceRoute(_ target: String) { workspaceRouteNavTarget = target; workspaceRouteNavSeq += 1 }

    func loadRightPanelTabsIfNeeded(for rawScope: String, projectSlug: String = "") {
        let scope = Self.normalizedRightPanelScope(rawScope)
        guard rightPanelTabsByScope[scope] == nil else { return }
        if let data = defaults.data(forKey: Self.rightPanelTabsStorageKey(for: scope)),
           let decoded = try? JSONDecoder().decode([RightPanelTabItem].self, from: data), !decoded.isEmpty {
            rightPanelTabsByScope[scope] = decoded
        } else {
            rightPanelTabsByScope[scope] = Self.defaultRightPanelTabs(projectSlug: projectSlug)
        }
        let saved = defaults.string(forKey: Self.rightPanelActiveTabStorageKey(for: scope)) ?? ""
        activeRightPanelTabIdByScope[scope] = (!saved.isEmpty && rightPanelTabsByScope[scope]?.contains(where: { $0.id == saved }) == true)
            ? saved : (rightPanelTabsByScope[scope]?.first(where: { $0.legacyTab == rightPanelTab })?.id ?? rightPanelTabsByScope[scope]?.first?.id ?? "")
    }

    func setRightPanelScope(_ rawScope: String, projectSlug: String = "") {
        let scope = Self.normalizedRightPanelScope(rawScope)
        loadRightPanelTabsIfNeeded(for: scope, projectSlug: projectSlug)
        if rightPanelScopeKey != scope {
            rightPanelScopeKey = scope
            rightPanelFileModel.target = nil
            rightPanelShowFilesList = true
            rightPanelQuickOpen = false
            let nextCanon = CalmRailModel.canonicalProjectSlug(projectSlug, projects: projects)
            if nextCanon.isEmpty || rightPanelFilesSlug.caseInsensitiveCompare(nextCanon) != .orderedSame {
                rightPanelProjectFiles = []
                rightPanelProjectArtifacts = []
                rightPanelFilesSlug = ""
                rightPanelLoadingFiles = false
            }
        }
        if let active = activeRightPanelTab { setLegacyTabSynced(active.legacyTab) }
    }

    var rightPanelTabs: [RightPanelTabItem] {
        let scope = Self.normalizedRightPanelScope(rightPanelScopeKey)
        if let list = rightPanelTabsByScope[scope] { return list }
        if let data = defaults.data(forKey: Self.rightPanelTabsStorageKey(for: scope)),
           let decoded = try? JSONDecoder().decode([RightPanelTabItem].self, from: data), !decoded.isEmpty { return decoded }
        return Self.defaultRightPanelTabs()
    }

    var activeRightPanelTabId: String {
        let scope = Self.normalizedRightPanelScope(rightPanelScopeKey), tabs = rightPanelTabs
        if let id = activeRightPanelTabIdByScope[scope], tabs.contains(where: { $0.id == id }) { return id }
        if let saved = defaults.string(forKey: Self.rightPanelActiveTabStorageKey(for: scope)), tabs.contains(where: { $0.id == saved }) { return saved }
        return tabs.first(where: { $0.legacyTab == rightPanelTab })?.id ?? tabs.first?.id ?? ""
    }

    var activeRightPanelTab: RightPanelTabItem? { let tabs = rightPanelTabs, aid = activeRightPanelTabId; return tabs.first(where: { $0.id == aid }) ?? tabs.first }
    private func setLegacyTabSynced(_ legacy: RightPanelTab) { syncingRightPanelTab = true; rightPanelTab = legacy; syncingRightPanelTab = false }

    private func persistRightPanelTabs(for rawScope: String) {
        let scope = Self.normalizedRightPanelScope(rawScope)
        if let list = rightPanelTabsByScope[scope], let encoded = try? JSONEncoder().encode(list) { defaults.set(encoded, forKey: Self.rightPanelTabsStorageKey(for: scope)) }
        if let activeId = activeRightPanelTabIdByScope[scope] { defaults.set(activeId, forKey: Self.rightPanelActiveTabStorageKey(for: scope)) }
    }

    private func ensureTabsInitialized(projectSlug: String = "") -> String {
        let scope = Self.normalizedRightPanelScope(rightPanelScopeKey)
        loadRightPanelTabsIfNeeded(for: scope, projectSlug: projectSlug); return scope
    }

    func selectRightPanelTab(id: String) {
        let scope = ensureTabsInitialized()
        guard let tab = rightPanelTabsByScope[scope]?.first(where: { $0.id == id }) else { return }
        activeRightPanelTabIdByScope[scope] = id; setLegacyTabSynced(tab.legacyTab); persistRightPanelTabs(for: scope)
    }

    func syncRightPanelTabFromLegacy(_ legacy: RightPanelTab) {
        let scope = ensureTabsInitialized(), tabs = rightPanelTabsByScope[scope] ?? []
        if let curId = activeRightPanelTabIdByScope[scope], let cur = tabs.first(where: { $0.id == curId }), cur.kind != .empty, cur.legacyTab == legacy { return }
        if let ex = tabs.first(where: { $0.kind != .empty && $0.legacyTab == legacy }) { activeRightPanelTabIdByScope[scope] = ex.id; persistRightPanelTabs(for: scope); return }
        let kind: RightPanelTabKind = legacy == .files ? .files : (legacy == .changes ? .changes : (legacy == .browser ? .browser : (legacy == .terminal ? .terminal : .subagents)))
        _ = openBuiltInTab(kind: kind, activatePanel: false)
    }

    @discardableResult
    func openEmptyTab(projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        var n = list.filter { $0.kind == .empty }.count + 1
        while list.contains(where: { $0.id == "empty:\(n)" }) { n += 1 }
        let tab = RightPanelTabItem(id: "empty:\(n)", kind: .empty, title: "New Tab", closable: true, projectSlug: projectSlug)
        list.append(tab); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return tab
    }

    @discardableResult
    func replaceRightPanelTab(id oldId: String, with rep: RightPanelTabItem, activatePanel: Bool = true) -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: rep.projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        if let exIdx = list.firstIndex(where: { $0.id == rep.id && $0.id != oldId }) {
            list[exIdx].title = rep.title
            if !rep.target.isEmpty { list[exIdx].target = rep.target }
            if !rep.url.isEmpty { list[exIdx].url = rep.url }
            if !rep.subId.isEmpty { list[exIdx].subId = rep.subId }
            if rep.taskId > 0 { list[exIdx].taskId = rep.taskId }
            list.removeAll { $0.id == oldId }
        } else if let idx = list.firstIndex(where: { $0.id == oldId }) { list[idx] = rep }
        else { list.append(rep) }
        rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = rep.id
        setLegacyTabSynced(rep.legacyTab); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return list.first(where: { $0.id == rep.id }) ?? rep
    }

    private func activeEmptyTabId(in scope: String) -> String? {
        guard let aid = activeRightPanelTabIdByScope[scope], rightPanelTabsByScope[scope]?.first(where: { $0.id == aid })?.kind == .empty else { return nil }
        return aid
    }

    @discardableResult
    func openBuiltInTab(kind: RightPanelTabKind, projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        if kind == .empty { return openEmptyTab(projectSlug: projectSlug, activatePanel: activatePanel) }
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        if kind == .browser {
            if let ex = list.first(where: { $0.kind == .browser }) {
                activeRightPanelTabIdByScope[scope] = ex.id; setLegacyTabSynced(.browser)
                if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return ex
            }
            return openBrowserTab(url: rightPanelBrowserURL, projectSlug: projectSlug, activatePanel: activatePanel)
        }
        let builtInId = kind == .terminal ? "terminal:\(UUID().uuidString.prefix(8))" : "builtin:\(kind.rawValue)"
        if kind != .terminal, let ex = list.first(where: { $0.id == builtInId || $0.kind == kind }) {
            activeRightPanelTabIdByScope[scope] = ex.id; setLegacyTabSynced(ex.legacyTab)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return ex
        }
        let titles: [RightPanelTabKind: String] = [.empty: "New Tab", .files: "Files", .terminal: "Terminal", .changes: "Changes", .subagents: "Subagents", .browser: "Browser", .file: "File", .subagent: "Subagent"]
        let item = RightPanelTabItem(id: builtInId, kind: kind, title: titles[kind] ?? "Tab", projectSlug: projectSlug)
        if let emptyId = activeEmptyTabId(in: scope) { return replaceRightPanelTab(id: emptyId, with: item, activatePanel: activatePanel) }
        list.append(item); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = item.id
        setLegacyTabSynced(item.legacyTab); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return item
    }

    @discardableResult
    func openFileTab(path raw: String, projectSlug: String? = nil, baseDir: String? = nil, title: String? = nil) -> RightPanelTabItem? {
        let slug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? task.flatMap { let c = CalmRailModel.canonicalProjectSlug($0.project, projects: projects); return c.isEmpty ? nil : c }
        let dir = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? slug.flatMap { resolvedProjectBaseDir(slug: $0) }
        guard let parsed = FileViewerTarget.parse(raw, baseDir: dir, projectSlug: slug) else { return nil }
        let tabTitle = (title?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? parsed.name
        let scope = ensureTabsInitialized(projectSlug: slug ?? ""), tabId = "file:\(parsed.path.lowercased())"
        var list = rightPanelTabsByScope[scope] ?? []
        let tab: RightPanelTabItem
        if let idx = list.firstIndex(where: { $0.id == tabId }) {
            list[idx].title = tabTitle; list[idx].target = raw; list[idx].projectSlug = slug ?? parsed.projectSlug ?? ""; tab = list[idx]
            rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        } else {
            let next = RightPanelTabItem(id: tabId, kind: .file, title: tabTitle, target: raw, projectSlug: slug ?? parsed.projectSlug ?? "")
            if let emptyId = activeEmptyTabId(in: scope) {
                tab = replaceRightPanelTab(id: emptyId, with: next, activatePanel: true)
            } else {
                list.append(next); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = next.id; tab = next
            }
        }
        let model = rightPanelFileModelsByTab[tab.id] ?? { let m = FileViewerModel(); rightPanelFileModelsByTab[tab.id] = m; return m }()
        model.load(target: parsed, pushHistory: model.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir)
        if tabTitle != parsed.name && model.displayName == parsed.name { model.displayName = tabTitle }
        rightPanelFileModel.load(target: parsed, pushHistory: rightPanelFileModel.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir)
        if tabTitle != parsed.name && rightPanelFileModel.displayName == parsed.name { rightPanelFileModel.displayName = tabTitle }
        rightPanelShowFilesList = false; setLegacyTabSynced(.files); rightPanelOpen = true; persistRightPanelTabs(for: scope)
        return tab
    }

    func fileModel(forTab tab: RightPanelTabItem, localBaseDir: String?) -> FileViewerModel {
        let model = rightPanelFileModelsByTab[tab.id] ?? { let m = FileViewerModel(); rightPanelFileModelsByTab[tab.id] = m; return m }()
        if model.target == nil, !tab.target.isEmpty {
            let slug = tab.projectSlug.isEmpty ? nil : tab.projectSlug, dir = localBaseDir ?? slug.flatMap { resolvedProjectBaseDir(slug: $0) }
            if let parsed = FileViewerTarget.parse(tab.target, baseDir: dir, projectSlug: slug) { model.load(target: parsed, pushHistory: false, projectSlug: slug, baseDir: dir) }
        }
        return model
    }

    static func browserTabLabel(url: String, pageTitle: String) -> String {
        let t = pageTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        if !t.isEmpty { return t.count > 22 ? String(t.prefix(21)) + "…" : t }
        if let host = URL(string: url)?.host, !host.isEmpty {
            let clean = host.hasPrefix("www.") ? String(host.dropFirst(4)) : host
            return clean.count > 22 ? String(clean.prefix(21)) + "…" : clean
        }
        return "Browser"
    }

    @discardableResult
    func openBrowserTab(url rawURL: String = "", title rawTitle: String = "", projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: projectSlug), normURL = rawURL.trimmingCharacters(in: .whitespacesAndNewlines)
        var list = rightPanelTabsByScope[scope] ?? []
        if !normURL.isEmpty, let ex = list.first(where: { $0.kind == .browser && $0.url.caseInsensitiveCompare(normURL) == .orderedSame }) {
            activeRightPanelTabIdByScope[scope] = ex.id; rightPanelBrowserURL = normURL; setLegacyTabSynced(.browser)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return ex
        }
        let tab = RightPanelTabItem(id: "browser:\(UUID().uuidString.prefix(8))", kind: .browser, title: Self.browserTabLabel(url: normURL, pageTitle: rawTitle), url: normURL, projectSlug: projectSlug)
        if !normURL.isEmpty { rightPanelBrowserURL = normURL }
        if let emptyId = activeEmptyTabId(in: scope) { return replaceRightPanelTab(id: emptyId, with: tab, activatePanel: activatePanel) }
        list.append(tab); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        setLegacyTabSynced(.browser); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return tab
    }

    func updateBrowserTabURL(tabId: String, url: String, pageTitle: String = "") {
        let scope = ensureTabsInitialized()
        guard var list = rightPanelTabsByScope[scope], let idx = list.firstIndex(where: { $0.id == tabId && $0.kind == .browser }) else { return }
        let clean = url.trimmingCharacters(in: .whitespacesAndNewlines), nextTitle = Self.browserTabLabel(url: clean, pageTitle: pageTitle)
        if list[idx].url == clean && list[idx].title == nextTitle { return }
        list[idx].url = clean; list[idx].title = nextTitle; rightPanelTabsByScope[scope] = list; persistRightPanelTabs(for: scope)
    }

    @discardableResult
    func openSubagentTab(subId: String, title: String, taskId: Int, projectSlug: String = "") -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: projectSlug), clean = title.trimmingCharacters(in: .whitespacesAndNewlines), tabId = "sub:\(subId)"
        var list = rightPanelTabsByScope[scope] ?? []
        let tab: RightPanelTabItem
        if let idx = list.firstIndex(where: { $0.id == tabId }) {
            list[idx].title = clean.isEmpty ? "Subagent" : clean; if taskId > 0 { list[idx].taskId = taskId }; tab = list[idx]
            rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        } else {
            let next = RightPanelTabItem(id: tabId, kind: .subagent, title: clean.isEmpty ? "Subagent" : clean, subId: subId, taskId: taskId, projectSlug: projectSlug)
            if let emptyId = activeEmptyTabId(in: scope) {
                tab = replaceRightPanelTab(id: emptyId, with: next, activatePanel: true)
            } else {
                list.append(next); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = next.id; tab = next
            }
        }
        setLegacyTabSynced(.subagents); rightPanelOpen = true; persistRightPanelTabs(for: scope)
        if let hit = SubagentItem.resolveWaiting(id: subId, in: subagents) ?? subagents.first(where: { $0.id == subId || ($0.taskId > 0 && "\($0.taskId)" == subId) }) {
            openSubagentHistory(hit, parentTaskId: taskId > 0 ? taskId : nil)
        }
        return tab
    }

    func closeRightPanelTab(id: String) {
        let scope = ensureTabsInitialized()
        guard var list = rightPanelTabsByScope[scope], let idx = list.firstIndex(where: { $0.id == id }) else { return }
        let removed = list.remove(at: idx); rightPanelFileModelsByTab.removeValue(forKey: id)
        if removed.kind == .subagent, inspectedSubagent?.id == removed.subId { inspectedSubagent = nil }
        if list.isEmpty {
            rightPanelTabsByScope[scope] = Self.defaultRightPanelTabs()
            activeRightPanelTabIdByScope[scope] = rightPanelTabsByScope[scope]?.first?.id ?? ""
            rightPanelOpen = false; persistRightPanelTabs(for: scope); return
        }
        rightPanelTabsByScope[scope] = list
        if activeRightPanelTabIdByScope[scope] == id {
            let nextTab = list[min(idx, list.count - 1)]
            activeRightPanelTabIdByScope[scope] = nextTab.id; setLegacyTabSynced(nextTab.legacyTab)
        }
        persistRightPanelTabs(for: scope)
    }
}

struct FileTypeIcon: View {
    let path: String; var size: CGFloat = 15
    struct Spec { let symbol: String?; let label: String?; let color: Color }
    private static let table: [String: Spec] = [
        "swift": Spec(symbol: "swift", label: nil, color: Ink.alert), "rs": Spec(symbol: nil, label: "RS", color: Color(hex: 0xD98B6C)),
        "ts": Spec(symbol: nil, label: "TS", color: Ink.honey), "tsx": Spec(symbol: nil, label: "TS", color: Ink.honey),
        "js": Spec(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)), "mjs": Spec(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)),
        "cjs": Spec(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)), "jsx": Spec(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)),
        "svelte": Spec(symbol: nil, label: "SV", color: Ink.alert), "py": Spec(symbol: nil, label: "PY", color: Ink.link),
        "md": Spec(symbol: nil, label: "MD", color: Ink.link), "markdown": Spec(symbol: nil, label: "MD", color: Ink.link),
        "mdx": Spec(symbol: nil, label: "MD", color: Ink.link), "json": Spec(symbol: nil, label: "{}", color: Ink.muted),
        "css": Spec(symbol: nil, label: "CS", color: Ink.honey), "scss": Spec(symbol: nil, label: "CS", color: Ink.honey),
        "html": Spec(symbol: nil, label: "HT", color: Ink.alert), "htm": Spec(symbol: nil, label: "HT", color: Ink.alert),
        "sh": Spec(symbol: "terminal", label: nil, color: Ink.good), "zsh": Spec(symbol: "terminal", label: nil, color: Ink.good),
        "bash": Spec(symbol: "terminal", label: nil, color: Ink.good), "sql": Spec(symbol: nil, label: "SQ", color: Color(hex: 0x9AA7D9)),
        "yaml": Spec(symbol: nil, label: "YM", color: Ink.muted), "yml": Spec(symbol: nil, label: "YM", color: Ink.muted),
        "toml": Spec(symbol: nil, label: "TM", color: Ink.muted), "go": Spec(symbol: nil, label: "GO", color: Color(hex: 0x7EB8D4)),
        "c": Spec(symbol: nil, label: "C", color: Ink.muted), "h": Spec(symbol: nil, label: "C", color: Ink.muted),
        "cpp": Spec(symbol: nil, label: "C+", color: Ink.muted), "pdf": Spec(symbol: nil, label: "PD", color: Ink.alert),
        "png": Spec(symbol: "photo", label: nil, color: Ink.good), "jpg": Spec(symbol: "photo", label: nil, color: Ink.good),
        "jpeg": Spec(symbol: "photo", label: nil, color: Ink.good), "webp": Spec(symbol: "photo", label: nil, color: Ink.good),
        "gif": Spec(symbol: "photo", label: nil, color: Ink.good), "svg": Spec(symbol: "photo", label: nil, color: Ink.good),
        "heic": Spec(symbol: "photo", label: nil, color: Ink.good), "m4v": Spec(symbol: "film", label: nil, color: Ink.link),
        "mp4": Spec(symbol: "film", label: nil, color: Ink.link), "mov": Spec(symbol: "film", label: nil, color: Ink.link),
        "webm": Spec(symbol: "film", label: nil, color: Ink.link), "wav": Spec(symbol: "waveform", label: nil, color: Ink.link),
        "mp3": Spec(symbol: "waveform", label: nil, color: Ink.link), "m4a": Spec(symbol: "waveform", label: nil, color: Ink.link),
        "ogg": Spec(symbol: "waveform", label: nil, color: Ink.link), "aac": Spec(symbol: "waveform", label: nil, color: Ink.link),
        "flac": Spec(symbol: "waveform", label: nil, color: Ink.link),
    ]
    static func spec(for rawPath: String) -> Spec {
        let base = String((rawPath.split(separator: "?", maxSplits: 1).first ?? rawPath[...]).split(separator: "#", maxSplits: 1).first ?? "")
        return table[(base as NSString).pathExtension.lowercased()] ?? Spec(symbol: "doc.text", label: nil, color: Ink.muted)
    }
    var body: some View {
        let sp = Self.spec(for: path)
        Group {
            if let lbl = sp.label {
                Text(lbl).font(.system(size: max(8, size * 0.56), weight: .semibold, design: .monospaced)).foregroundStyle(sp.color).lineLimit(1).minimumScaleFactor(0.75)
                    .frame(width: size + 5, height: size + 1).background(sp.color.opacity(0.14), in: RoundedRectangle(cornerRadius: 4))
                    .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(sp.color.opacity(0.28), lineWidth: 0.5))
            } else {
                Image(systemName: sp.symbol ?? "doc.text").font(.system(size: max(10, size * 0.76), weight: .medium)).foregroundStyle(sp.color).frame(width: size + 5, height: size + 1)
            }
        }.accessibilityHidden(true)
    }
}
