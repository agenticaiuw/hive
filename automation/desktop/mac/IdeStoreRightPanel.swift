import Foundation
import SwiftUI

enum RightPanelTabKind: String, Codable, Equatable, CaseIterable { case files, file, changes, subagents, subagent, browser }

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
        case .files, .file: return .files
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
        [
            RightPanelTabItem(id: "builtin:files", kind: .files, title: "Files", projectSlug: projectSlug),
            RightPanelTabItem(id: "builtin:changes", kind: .changes, title: "Changes", projectSlug: projectSlug),
            RightPanelTabItem(id: "builtin:subagents", kind: .subagents, title: "Subagents", projectSlug: projectSlug),
        ]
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
        if let curId = activeRightPanelTabIdByScope[scope], let cur = tabs.first(where: { $0.id == curId }), cur.legacyTab == legacy { return }
        if let ex = tabs.first(where: { $0.legacyTab == legacy }) { activeRightPanelTabIdByScope[scope] = ex.id; persistRightPanelTabs(for: scope); return }
        let kind: RightPanelTabKind = legacy == .files ? .files : (legacy == .changes ? .changes : (legacy == .browser ? .browser : .subagents))
        _ = openBuiltInTab(kind: kind, activatePanel: false)
    }

    @discardableResult
    func openBuiltInTab(kind: RightPanelTabKind, projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        if kind == .browser {
            if let ex = list.first(where: { $0.kind == .browser }) {
                activeRightPanelTabIdByScope[scope] = ex.id; setLegacyTabSynced(.browser)
                if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return ex
            }
            return openBrowserTab(url: rightPanelBrowserURL, projectSlug: projectSlug, activatePanel: activatePanel)
        }
        let builtInId = "builtin:\(kind.rawValue)"
        if let ex = list.first(where: { $0.id == builtInId || $0.kind == kind }) {
            activeRightPanelTabIdByScope[scope] = ex.id; setLegacyTabSynced(ex.legacyTab)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return ex
        }
        let titles: [RightPanelTabKind: String] = [.files: "Files", .changes: "Changes", .subagents: "Subagents", .browser: "Browser", .file: "File", .subagent: "Subagent"]
        let item = RightPanelTabItem(id: builtInId, kind: kind, title: titles[kind] ?? "Tab", projectSlug: projectSlug)
        list.append(item); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = item.id
        setLegacyTabSynced(item.legacyTab); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return item
    }

    @discardableResult
    func openFileTab(path raw: String, projectSlug: String? = nil, baseDir: String? = nil) -> RightPanelTabItem? {
        let slug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? task.flatMap { let c = CalmRailModel.canonicalProjectSlug($0.project, projects: projects); return c.isEmpty ? nil : c }
        let dir = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? slug.flatMap { resolvedProjectBaseDir(slug: $0) }
        guard let parsed = FileViewerTarget.parse(raw, baseDir: dir, projectSlug: slug) else { return nil }
        let scope = ensureTabsInitialized(projectSlug: slug ?? ""), tabId = "file:\(parsed.path.lowercased())"
        var list = rightPanelTabsByScope[scope] ?? []
        let tab: RightPanelTabItem
        if let idx = list.firstIndex(where: { $0.id == tabId }) {
            list[idx].title = parsed.name; list[idx].target = raw; list[idx].projectSlug = slug ?? parsed.projectSlug ?? ""; tab = list[idx]
        } else {
            tab = RightPanelTabItem(id: tabId, kind: .file, title: parsed.name, target: raw, projectSlug: slug ?? parsed.projectSlug ?? "")
            list.append(tab)
        }
        rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        let model = rightPanelFileModelsByTab[tab.id] ?? { let m = FileViewerModel(); rightPanelFileModelsByTab[tab.id] = m; return m }()
        model.load(target: parsed, pushHistory: model.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir)
        rightPanelFileModel.load(target: parsed, pushHistory: rightPanelFileModel.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir)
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
        list.append(tab); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        if !normURL.isEmpty { rightPanelBrowserURL = normURL }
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
        } else {
            tab = RightPanelTabItem(id: tabId, kind: .subagent, title: clean.isEmpty ? "Subagent" : clean, subId: subId, taskId: taskId, projectSlug: projectSlug)
            list.append(tab)
        }
        rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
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
