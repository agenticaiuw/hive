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
    var fromNewTab: Bool = false

    init(id: String = UUID().uuidString, kind: RightPanelTabKind, title: String, closable: Bool = true,
         target: String = "", url: String = "", subId: String = "", taskId: Int = 0, projectSlug: String = "", fromNewTab: Bool = false) {
        self.id = id; self.kind = kind; self.title = title; self.closable = closable
        self.target = target; self.url = url; self.subId = subId; self.taskId = taskId; self.projectSlug = projectSlug; self.fromNewTab = fromNewTab
    }

    private enum CodingKeys: String, CodingKey { case id, kind, title, closable, target, url, subId, taskId, projectSlug, fromNewTab }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        kind = try c.decode(RightPanelTabKind.self, forKey: .kind)
        title = try c.decode(String.self, forKey: .title)
        closable = try c.decodeIfPresent(Bool.self, forKey: .closable) ?? true
        target = try c.decodeIfPresent(String.self, forKey: .target) ?? ""
        url = try c.decodeIfPresent(String.self, forKey: .url) ?? ""
        subId = try c.decodeIfPresent(String.self, forKey: .subId) ?? ""
        taskId = try c.decodeIfPresent(Int.self, forKey: .taskId) ?? 0
        projectSlug = try c.decodeIfPresent(String.self, forKey: .projectSlug) ?? ""
        fromNewTab = try c.decodeIfPresent(Bool.self, forKey: .fromNewTab) ?? false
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
    static func rightPanelOpenStorageKey(for scope: String) -> String { "hive.rightPanelOpen.\(normalizedRightPanelScope(scope))" }
    static func rightPanelScopeProjectSlug(_ rawScope: String) -> String? {
        let s = normalizedRightPanelScope(rawScope)
        guard s.hasPrefix("proj:") else { return nil }
        let slug = String(s.dropFirst(5)).trimmingCharacters(in: .whitespacesAndNewlines)
        return slug.isEmpty ? nil : slug
    }
    private static func sanitizeRightPanelTabs(_ tabs: [RightPanelTabItem], forScope scope: String) -> [RightPanelTabItem] {
        let scopeProj = rightPanelScopeProjectSlug(scope)
        return tabs.filter { tab in
            if tab.kind == .changes { return false }
            if let scopeProj, !tab.projectSlug.isEmpty, tab.projectSlug.caseInsensitiveCompare(scopeProj) != .orderedSame { return false }
            return true
        }
    }
    static func defaultRightPanelTabs(projectSlug: String = "") -> [RightPanelTabItem] {
        [RightPanelTabItem(id: "empty:1", kind: .empty, title: "New Tab", closable: true, projectSlug: projectSlug)]
    }
    func requestWorkspaceRoute(_ target: String) { workspaceRouteNavTarget = target; workspaceRouteNavSeq += 1 }

    func loadRightPanelTabsIfNeeded(for rawScope: String, projectSlug: String = "") {
        let scope = Self.normalizedRightPanelScope(rawScope)
        guard rightPanelTabsByScope[scope] == nil else { return }
        if let data = defaults.data(forKey: Self.rightPanelTabsStorageKey(for: scope)),
           let decoded = try? JSONDecoder().decode([RightPanelTabItem].self, from: data) {
            let cleaned = Self.sanitizeRightPanelTabs(decoded, forScope: scope)
            rightPanelTabsByScope[scope] = cleaned.isEmpty ? Self.defaultRightPanelTabs(projectSlug: projectSlug) : cleaned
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
            inspectedSubagent = nil
            inspectedSubagentParentTaskId = 0
            subagentLog = []
            loadingSubagent = false
            rightPanelFullscreen = false
            rightPanelFileModel.target = nil
            rightPanelShowFilesList = true
            rightPanelQuickOpen = false
            let nextOpen: Bool = {
                if scope == "global" { return false }
                if let mem = rightPanelOpenByScope[scope] { return mem }
                let key = Self.rightPanelOpenStorageKey(for: scope)
                return defaults.object(forKey: key) != nil ? defaults.bool(forKey: key) : false
            }()
            syncingRightPanelOpen = true; rightPanelOpen = nextOpen; syncingRightPanelOpen = false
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
        if let list = rightPanelTabsByScope[scope] {
            let cleaned = Self.sanitizeRightPanelTabs(list, forScope: scope)
            return cleaned.isEmpty ? Self.defaultRightPanelTabs() : cleaned
        }
        if let data = defaults.data(forKey: Self.rightPanelTabsStorageKey(for: scope)),
           let decoded = try? JSONDecoder().decode([RightPanelTabItem].self, from: data) {
            let cleaned = Self.sanitizeRightPanelTabs(decoded, forScope: scope)
            if !cleaned.isEmpty { return cleaned }
        }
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
        let cleanSlug = CalmRailModel.canonicalProjectSlug(projectSlug, projects: projects)
        if CalmRailModel.isNamedProject(cleanSlug) {
            let targetScope = Self.normalizedRightPanelScope("proj:\(cleanSlug)")
            if Self.normalizedRightPanelScope(rightPanelScopeKey) != targetScope {
                setRightPanelScope(targetScope, projectSlug: cleanSlug)
            }
        }
        let scope = Self.normalizedRightPanelScope(rightPanelScopeKey)
        loadRightPanelTabsIfNeeded(for: scope, projectSlug: cleanSlug); return scope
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
        let kind: RightPanelTabKind = (legacy == .files || legacy == .changes) ? .files : (legacy == .browser ? .browser : (legacy == .terminal ? .terminal : .subagents))
        _ = openBuiltInTab(kind: kind, activatePanel: false)
    }

    @discardableResult
    func openEmptyTab(projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        if let existing = list.first(where: { $0.kind == .empty }) {
            activeRightPanelTabIdByScope[scope] = existing.id; setLegacyTabSynced(.files)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return existing
        }
        var n = 1; while list.contains(where: { $0.id == "empty:\(n)" }) { n += 1 }
        let tab = RightPanelTabItem(id: "empty:\(n)", kind: .empty, title: "New Tab", closable: true, projectSlug: projectSlug)
        list.append(tab); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = tab.id
        setLegacyTabSynced(.files); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return tab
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
            list[exIdx].fromNewTab = rep.fromNewTab
            list.removeAll { $0.id == oldId }
        } else if let idx = list.firstIndex(where: { $0.id == oldId }) { list[idx] = rep }
        else { list.append(rep) }
        rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = rep.id
        setLegacyTabSynced(rep.legacyTab); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return list.first(where: { $0.id == rep.id }) ?? rep
    }

    func returnRightPanelTabToNewTab(id: String, projectSlug: String = "") {
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        guard var list = rightPanelTabsByScope[scope], let idx = list.firstIndex(where: { $0.id == id }) else { return }
        let removed = list[idx]
        rightPanelFileModelsByTab.removeValue(forKey: id)
        if removed.kind == .subagent {
            if inspectedSubagent?.id == removed.subId || (removed.taskId > 0 && inspectedSubagent?.taskId == removed.taskId) {
                inspectedSubagent = nil
            }
        } else if removed.kind == .subagents {
            inspectedSubagent = nil
        }
        var n = 1; while list.contains(where: { $0.id == "empty:\(n)" }) { n += 1 }
        let nextSlug = projectSlug.isEmpty ? removed.projectSlug : projectSlug
        let emptyTab = RightPanelTabItem(id: "empty:\(n)", kind: .empty, title: "New Tab", closable: true, projectSlug: nextSlug)
        list[idx] = emptyTab
        rightPanelTabsByScope[scope] = list
        activeRightPanelTabIdByScope[scope] = emptyTab.id
        setLegacyTabSynced(.files)
        persistRightPanelTabs(for: scope)
    }

    private func activeEmptyTabId(in scope: String) -> String? {
        guard let aid = activeRightPanelTabIdByScope[scope], rightPanelTabsByScope[scope]?.first(where: { $0.id == aid })?.kind == .empty else { return nil }
        return aid
    }

    @discardableResult
    func openBuiltInTab(kind rawKind: RightPanelTabKind, projectSlug: String = "", activatePanel: Bool = true) -> RightPanelTabItem {
        let kind: RightPanelTabKind = rawKind == .changes ? .files : rawKind
        if kind == .empty { return openEmptyTab(projectSlug: projectSlug, activatePanel: activatePanel) }
        let scope = ensureTabsInitialized(projectSlug: projectSlug)
        var list = rightPanelTabsByScope[scope] ?? []
        if kind == .browser {
            if let idx = list.firstIndex(where: { $0.kind == .browser }) {
                list[idx].fromNewTab = false; rightPanelTabsByScope[scope] = list
                activeRightPanelTabIdByScope[scope] = list[idx].id; setLegacyTabSynced(.browser)
                if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return list[idx]
            }
            return openBrowserTab(url: rightPanelBrowserURL, projectSlug: projectSlug, activatePanel: activatePanel)
        }
        let builtInId = kind == .terminal ? "terminal:\(UUID().uuidString.prefix(8))" : "builtin:\(kind.rawValue)"
        if kind != .terminal, let idx = list.firstIndex(where: { $0.id == builtInId || $0.kind == kind }) {
            list[idx].fromNewTab = false; rightPanelTabsByScope[scope] = list
            activeRightPanelTabIdByScope[scope] = list[idx].id; setLegacyTabSynced(list[idx].legacyTab)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return list[idx]
        }
        let titles: [RightPanelTabKind: String] = [.empty: "New Tab", .files: "Files", .terminal: "Terminal", .changes: "Changes", .subagents: "Subagents", .browser: "Browser", .file: "File", .subagent: "Subagent"]
        let item = RightPanelTabItem(id: builtInId, kind: kind, title: titles[kind] ?? "Tab", projectSlug: projectSlug)
        if let emptyId = activeEmptyTabId(in: scope) { return replaceRightPanelTab(id: emptyId, with: item, activatePanel: activatePanel) }
        list.append(item); rightPanelTabsByScope[scope] = list; activeRightPanelTabIdByScope[scope] = item.id
        setLegacyTabSynced(item.legacyTab); if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope)
        return item
    }

    @discardableResult
    func openFileTab(path raw: String, projectSlug: String? = nil, baseDir: String? = nil, title: String? = nil, inlineDiff: String? = nil, preferDiff: Bool = false) -> RightPanelTabItem? {
        let slug = (projectSlug?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? task.flatMap { let c = CalmRailModel.canonicalProjectSlug($0.project, projects: projects); return c.isEmpty ? nil : c }
        let dir = (baseDir?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? slug.flatMap { resolvedProjectBaseDir(slug: $0) }
        guard let parsed = FileViewerTarget.parse(raw, baseDir: dir, projectSlug: slug) else { return nil }
        let tabTitle = (title?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? parsed.name
        let scope = ensureTabsInitialized(projectSlug: slug ?? ""), tabId = "file:\(parsed.path.lowercased())"
        var list = rightPanelTabsByScope[scope] ?? []
        let tab: RightPanelTabItem
        if let idx = list.firstIndex(where: { $0.id == tabId }) {
            list[idx].title = tabTitle; list[idx].target = raw; list[idx].projectSlug = slug ?? parsed.projectSlug ?? ""; list[idx].fromNewTab = false; tab = list[idx]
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
        model.load(target: parsed, pushHistory: model.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir, inlineDiff: inlineDiff, preferDiff: preferDiff)
        if tabTitle != parsed.name && model.displayName == parsed.name { model.displayName = tabTitle }
        rightPanelFileModel.load(target: parsed, pushHistory: rightPanelFileModel.target != nil, projectSlug: slug ?? parsed.projectSlug, baseDir: dir ?? parsed.baseDir, inlineDiff: inlineDiff, preferDiff: preferDiff)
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
        if !normURL.isEmpty, let idx = list.firstIndex(where: { $0.kind == .browser && $0.url.caseInsensitiveCompare(normURL) == .orderedSame }) {
            list[idx].fromNewTab = false; rightPanelTabsByScope[scope] = list
            activeRightPanelTabIdByScope[scope] = list[idx].id; rightPanelBrowserURL = normURL; setLegacyTabSynced(.browser)
            if activatePanel { rightPanelOpen = true }; persistRightPanelTabs(for: scope); return list[idx]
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
            list[idx].title = clean.isEmpty ? "Subagent" : clean; if taskId > 0 { list[idx].taskId = taskId }; list[idx].fromNewTab = false; tab = list[idx]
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
        "swift": .init(symbol: "swift", label: nil, color: Ink.alert), "rs": .init(symbol: nil, label: "RS", color: Color(hex: 0xD98B6C)),
        "ts": .init(symbol: nil, label: "TS", color: Ink.honey), "tsx": .init(symbol: nil, label: "TS", color: Ink.honey),
        "js": .init(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)), "mjs": .init(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)), "cjs": .init(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)), "jsx": .init(symbol: nil, label: "JS", color: Color(hex: 0x8BA6C9)),
        "svelte": .init(symbol: nil, label: "SV", color: Ink.alert), "py": .init(symbol: nil, label: "PY", color: Ink.link), "md": .init(symbol: nil, label: "MD", color: Ink.link), "markdown": .init(symbol: nil, label: "MD", color: Ink.link), "mdx": .init(symbol: nil, label: "MD", color: Ink.link),
        "json": .init(symbol: nil, label: "{}", color: Ink.muted), "css": .init(symbol: nil, label: "CS", color: Ink.honey), "scss": .init(symbol: nil, label: "CS", color: Ink.honey),
        "html": .init(symbol: nil, label: "HT", color: Ink.alert), "htm": .init(symbol: nil, label: "HT", color: Ink.alert), "sh": .init(symbol: "terminal", label: nil, color: Ink.good), "zsh": .init(symbol: "terminal", label: nil, color: Ink.good), "bash": .init(symbol: "terminal", label: nil, color: Ink.good),
        "sql": .init(symbol: nil, label: "SQ", color: Color(hex: 0x9AA7D9)), "yaml": .init(symbol: nil, label: "YM", color: Ink.muted), "yml": .init(symbol: nil, label: "YM", color: Ink.muted), "toml": .init(symbol: nil, label: "TM", color: Ink.muted),
        "go": .init(symbol: nil, label: "GO", color: Color(hex: 0x7EB8D4)), "c": .init(symbol: nil, label: "C", color: Ink.muted), "h": .init(symbol: nil, label: "C", color: Ink.muted), "cpp": .init(symbol: nil, label: "C+", color: Ink.muted), "pdf": .init(symbol: nil, label: "PD", color: Ink.alert),
        "png": .init(symbol: "photo", label: nil, color: Ink.good), "jpg": .init(symbol: "photo", label: nil, color: Ink.good), "jpeg": .init(symbol: "photo", label: nil, color: Ink.good), "webp": .init(symbol: "photo", label: nil, color: Ink.good), "gif": .init(symbol: "photo", label: nil, color: Ink.good), "svg": .init(symbol: "photo", label: nil, color: Ink.good), "heic": .init(symbol: "photo", label: nil, color: Ink.good),
        "m4v": .init(symbol: "film", label: nil, color: Ink.link), "mp4": .init(symbol: "film", label: nil, color: Ink.link), "mov": .init(symbol: "film", label: nil, color: Ink.link), "webm": .init(symbol: "film", label: nil, color: Ink.link),
        "wav": .init(symbol: "waveform", label: nil, color: Ink.link), "mp3": .init(symbol: "waveform", label: nil, color: Ink.link), "m4a": .init(symbol: "waveform", label: nil, color: Ink.link), "ogg": .init(symbol: "waveform", label: nil, color: Ink.link), "aac": .init(symbol: "waveform", label: nil, color: Ink.link), "flac": .init(symbol: "waveform", label: nil, color: Ink.link),
    ]
    static func spec(for rawPath: String) -> Spec { let b = String((rawPath.split(separator: "?", maxSplits: 1).first ?? rawPath[...]).split(separator: "#", maxSplits: 1).first ?? ""); return table[(b as NSString).pathExtension.lowercased()] ?? Spec(symbol: "doc.text", label: nil, color: Ink.muted) }
    private static func iconKind(for rawPath: String) -> String {
        let b = String((rawPath.split(separator: "?", maxSplits: 1).first ?? rawPath[...]).split(separator: "#", maxSplits: 1).first ?? ""), leaf = (b as NSString).lastPathComponent.lowercased()
        return (leaf == "dockerfile" || leaf.hasPrefix("dockerfile.") || leaf.hasPrefix("docker-compose")) ? "docker" : (leaf as NSString).pathExtension.lowercased()
    }
    private static let vectorExts: Set<String> = ["py", "swift", "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "html", "htm", "css", "scss", "svelte", "go", "rb", "java", "c", "h", "cpp", "cc", "hpp", "sh", "zsh", "bash", "md", "markdown", "mdx", "json", "sql", "docker", "toml", "yaml", "yml", "plist", "service", "ini", "conf", "pdf"]
    var body: some View {
        let k = Self.iconKind(for: path), sp = Self.spec(for: path)
        Group {
            if Self.vectorExts.contains(k) { LanguageVectorLogo(kind: k).frame(width: size + 3, height: size + 3) }
            else { Image(systemName: sp.symbol ?? "doc.text").font(.system(size: max(10, size * 0.78), weight: .medium)).foregroundStyle(sp.color).frame(width: size + 3, height: size + 3) }
        }.accessibilityHidden(true)
    }
}

private struct LanguageVectorLogo: View {
    let kind: String
    var body: some View {
        Canvas { ctx, sz in
            let s = min(sz.width, sz.height) / 16.0
            func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x * s, y: y * s) }
            func rr(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat = 0) -> Path { Path(roundedRect: CGRect(x: x * s, y: y * s, width: w * s, height: h * s), cornerRadius: r * s) }
            func el(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> Path { Path(ellipseIn: CGRect(x: x * s, y: y * s, width: w * s, height: h * s)) }
            func st(_ pts: [(CGFloat, CGFloat)], _ c: Color, _ w: CGFloat = 1.3) { var p = Path(); guard let f = pts.first else { return }; p.move(to: pt(f.0, f.1)); pts.dropFirst().forEach { p.addLine(to: pt($0.0, $0.1)) }; ctx.stroke(p, with: .color(c), style: StrokeStyle(lineWidth: w * s, lineCap: .round, lineJoin: .round)) }
            switch kind {
            case "py":
                var t = Path(); t.addPath(rr(4.5, 1.5, 6.5, 5.5, 2)); t.addPath(rr(1.8, 4.8, 6.4, 5.2, 1.8)); ctx.fill(t, with: .color(Color(hex: 0x3776AB)))
                var b = Path(); b.addPath(rr(5.0, 9.0, 6.5, 5.5, 2)); b.addPath(rr(7.8, 6.0, 6.4, 5.2, 1.8)); ctx.fill(b, with: .color(Color(hex: 0xE07A2F)))
                ctx.fill(el(5.8, 2.6, 1.3, 1.3), with: .color(Ink.bg)); ctx.fill(el(8.9, 12.1, 1.3, 1.3), with: .color(Ink.bg))
            case "swift":
                var p = Path(); p.move(to: pt(13.8, 11.4)); p.addQuadCurve(to: pt(9.5, 2.2), control: pt(14.6, 6.2)); p.addQuadCurve(to: pt(10.6, 7.6), control: pt(11.6, 5.4)); p.addQuadCurve(to: pt(4.0, 2.8), control: pt(7.6, 6.2)); p.addQuadCurve(to: pt(8.2, 8.6), control: pt(5.5, 6.0)); p.addQuadCurve(to: pt(2.2, 5.2), control: pt(5.0, 7.4)); p.addQuadCurve(to: pt(9.0, 11.2), control: pt(4.5, 9.6)); p.addQuadCurve(to: pt(1.8, 10.6), control: pt(5.4, 12.4)); p.addQuadCurve(to: pt(11.4, 13.0), control: pt(6.2, 14.8)); p.addQuadCurve(to: pt(14.2, 14.2), control: pt(13.2, 13.4)); p.closeSubpath(); ctx.fill(p, with: .color(Color(hex: 0xF05138)))
            case "rs":
                let rc = Color(hex: 0xDE6B35); for i in 0..<8 { let a = CGFloat(i) * .pi / 4; ctx.fill(el(8 + cos(a) * 6 - 1.3, 8 + sin(a) * 6 - 1.3, 2.6, 2.6), with: .color(rc)) }
                ctx.stroke(el(2.8, 2.8, 10.4, 10.4), with: .color(rc), lineWidth: 2.1 * s); ctx.fill(el(4.1, 4.1, 7.8, 7.8), with: .color(Ink.bg))
                st([(6.2, 10.8), (6.2, 5.2), (8.9, 5.2), (9.5, 6.2), (8.9, 7.6), (6.2, 7.6)], rc); st([(8.1, 7.6), (9.9, 10.8)], rc)
            case "ts", "tsx", "js", "jsx", "mjs", "cjs":
                let isTs = kind.hasPrefix("t"), fg = isTs ? Color.white : Ink.bg; ctx.fill(rr(1.5, 1.5, 13, 13, 2.5), with: .color(Color(hex: isTs ? 0x3178C6 : 0xD97706)))
                if isTs { st([(4.5, 8.2), (8.2, 8.2)], fg); st([(6.35, 8.2), (6.35, 12.6)], fg) } else { st([(7.4, 8.0), (7.4, 11.8), (6.2, 12.6), (5.0, 11.8)], fg) }
                st([(12.5, 8.5), (10.3, 8.2), (9.8, 9.6), (12.2, 10.6), (12.0, 12.4), (9.6, 12.4)], fg, 1.25)
            case "html", "htm", "css", "scss":
                let isH = kind.hasPrefix("h"); var sh = Path(); sh.move(to: pt(2.4, 2)); sh.addLine(to: pt(13.6, 2)); sh.addLine(to: pt(12.4, 12.2)); sh.addLine(to: pt(8, 14.4)); sh.addLine(to: pt(3.6, 12.2)); sh.closeSubpath(); ctx.fill(sh, with: .color(Color(hex: isH ? 0xE34F26 : 0x264DE4)))
                st(isH ? [(10.6, 5.2), (5.4, 5.2), (5.4, 7.8), (10.3, 7.8), (10.0, 10.8), (8, 11.5), (5.9, 10.8)] : [(5.3, 5.2), (10.7, 5.2), (9.8, 7.8), (6.2, 7.8), (10.3, 7.8), (9.9, 10.8), (8, 11.5), (5.8, 10.8)], .white, 1.2)
            case "svelte":
                ctx.fill(rr(3.2, 1.5, 9.6, 13, 4.4), with: .color(Color(hex: 0xFF3E00))); st([(10.0, 4.6), (6.8, 4.6), (5.6, 6.8), (9.8, 9.0), (8.8, 11.4), (5.8, 11.4)], .white, 1.45)
            case "go":
                let c = Color(hex: 0x00ADD8); st([(2.0, 6.2), (4.5, 6.2)], c, 1.15); st([(1.4, 8.2), (4.0, 8.2)], c, 1.15); st([(2.2, 10.2), (4.6, 10.2)], c, 1.15)
                st([(9.2, 5.4), (6.6, 5.4), (5.5, 8.0), (6.6, 10.6), (9.2, 10.6), (9.2, 8.2), (7.7, 8.2)], c); ctx.stroke(el(10.4, 5.4, 3.9, 5.2), with: .color(c), lineWidth: 1.3 * s)
            case "rb":
                var g = Path(); g.move(to: pt(4.2, 2.6)); g.addLine(to: pt(11.8, 2.6)); g.addLine(to: pt(14.4, 6.2)); g.addLine(to: pt(8, 13.8)); g.addLine(to: pt(1.6, 6.2)); g.closeSubpath(); ctx.fill(g, with: .color(Color(hex: 0xCC342D)))
                st([(1.8, 6.2), (14.2, 6.2)], .white.opacity(0.65), 0.9); st([(5.2, 2.8), (8, 13.4), (10.8, 2.8)], .white.opacity(0.55), 0.85)
            case "java":
                let c = Color(hex: 0xE76F00); st([(6.3, 4.6), (7.1, 3.0), (6.5, 1.6)], c, 1.1); st([(9.4, 4.6), (10.2, 3.0), (9.6, 1.6)], c, 1.1)
                ctx.fill(rr(4.0, 6.2, 7.6, 5.2, 1.8), with: .color(c)); ctx.stroke(el(10.6, 6.9, 2.6, 2.8), with: .color(c), lineWidth: 1.1 * s); st([(3.0, 13.0), (12.6, 13.0)], c, 1.3)
            case "c", "h", "cpp", "cc", "hpp":
                var hx = Path(); hx.move(to: pt(8, 1.4)); hx.addLine(to: pt(13.8, 4.7)); hx.addLine(to: pt(13.8, 11.3)); hx.addLine(to: pt(8, 14.6)); hx.addLine(to: pt(2.2, 11.3)); hx.addLine(to: pt(2.2, 4.7)); hx.closeSubpath(); ctx.fill(hx, with: .color(Color(hex: 0x00599C)))
                st([(9.4, 5.6), (6.6, 5.6), (5.5, 8.0), (6.6, 10.4), (9.4, 10.4)], .white)
                if kind.hasPrefix("cpp") || kind == "cc" || kind == "hpp" { st([(10.6, 8.0), (12.6, 8.0)], .white, 1.0); st([(11.6, 7.0), (11.6, 9.0)], .white, 1.0) }
            case "sh", "zsh", "bash":
                ctx.fill(rr(1.5, 2.2, 13, 11.6, 2.2), with: .color(Ink.card)); ctx.stroke(rr(1.5, 2.2, 13, 11.6, 2.2), with: .color(Ink.strong), lineWidth: 1.0 * s)
                st([(4.2, 5.6), (6.8, 7.8), (4.2, 10.0)], Color(hex: 0x4ADE80), 1.35); st([(8.0, 10.2), (11.6, 10.2)], Color(hex: 0x4ADE80), 1.35)
            case "md", "markdown", "mdx":
                let c = Color(hex: 0x60A5FA); ctx.stroke(rr(1.5, 2.6, 13, 10.8, 2.0), with: .color(c), lineWidth: 1.2 * s)
                st([(3.6, 10.4), (3.6, 5.6), (5.4, 8.0), (7.2, 5.6), (7.2, 10.4)], c, 1.2); st([(10.8, 5.4), (10.8, 10.4)], c, 1.2); st([(9.4, 9.0), (10.8, 10.6), (12.2, 9.0)], c, 1.2)
            case "json":
                st([(6.2, 3.2), (4.6, 3.6), (4.6, 7.0), (3.4, 8.0), (4.6, 9.0), (4.6, 12.4), (6.2, 12.8)], Ink.muted); st([(9.8, 3.2), (11.4, 3.6), (11.4, 7.0), (12.6, 8.0), (11.4, 9.0), (11.4, 12.4), (9.8, 12.8)], Ink.muted)
            case "sql":
                let c = Color(hex: 0x9AA7D9); ctx.stroke(el(3.0, 2.2, 10.0, 3.6), with: .color(c), lineWidth: 1.2 * s)
                var w = Path(); w.move(to: pt(3.0, 4.0)); w.addLine(to: pt(3.0, 11.8)); w.addQuadCurve(to: pt(13.0, 11.8), control: pt(8.0, 14.5)); w.addLine(to: pt(13.0, 4.0)); ctx.stroke(w, with: .color(c), lineWidth: 1.2 * s)
                var m = Path(); m.move(to: pt(3.0, 8.0)); m.addQuadCurve(to: pt(13.0, 8.0), control: pt(8.0, 10.2)); ctx.stroke(m, with: .color(c), lineWidth: 1.05 * s)
            case "docker":
                let c = Color(hex: 0x2496ED); for (x, y) in [(4.2, 5.2), (6.6, 5.2), (9.0, 5.2), (6.6, 2.8)] { ctx.fill(rr(x, y, 2.0, 2.0, 0.3), with: .color(c)) }
                var wh = Path(); wh.move(to: pt(2.2, 8.2)); wh.addLine(to: pt(12.2, 8.2)); wh.addQuadCurve(to: pt(14.4, 6.2), control: pt(13.8, 8.2)); wh.addQuadCurve(to: pt(11.4, 12.8), control: pt(14.0, 11.8)); wh.addQuadCurve(to: pt(2.2, 8.2), control: pt(3.5, 13.4)); wh.closeSubpath(); ctx.fill(wh, with: .color(c))
            case "pdf":
                let c = Color(hex: 0xF08A6C); ctx.stroke(rr(2.6, 1.6, 10.8, 12.8, 1.6), with: .color(c), lineWidth: 1.2 * s); ctx.fill(rr(4.2, 6.2, 7.6, 3.8, 0.8), with: .color(c))
            default:
                st([(2.8, 5.0), (13.2, 5.0)], Ink.muted, 1.2); st([(2.8, 8.0), (13.2, 8.0)], Ink.muted, 1.2); st([(2.8, 11.0), (13.2, 11.0)], Ink.muted, 1.2)
                ctx.fill(el(4.5, 3.7, 2.6, 2.6), with: .color(Ink.link)); ctx.fill(el(9.2, 6.7, 2.6, 2.6), with: .color(Ink.good)); ctx.fill(el(5.8, 9.7, 2.6, 2.6), with: .color(Ink.muted))
            }
        }
    }
}

struct FileStepLabel: View {
    let label: String; var filePath: String = ""; var font: Font = mono(11.5); var iconSize: CGFloat = 13; var fallbackColor: Color = Ink.text; var lineLimit: Int? = 1
    private static let verbs = ["edited ", "edit ", "wrote ", "write ", "created ", "create ", "modified ", "modify ", "updated ", "update ", "patched ", "patch ", "read ", "viewed ", "view ", "opened ", "open "]
    private static func split(_ label: String) -> (String, String) {
        let low = label.lowercased()
        for v in verbs where low.hasPrefix(v) {
            let verb = String(label.prefix(v.count - 1)), rest = String(label.dropFirst(v.count)).trimmingCharacters(in: .whitespaces)
            if !rest.isEmpty { return (verb, rest) }
        }
        return ("", label)
    }
    var body: some View {
        if filePath.isEmpty {
            Text(label).font(font).foregroundStyle(fallbackColor).lineLimit(lineLimit).multilineTextAlignment(.leading)
        } else {
            let (verb, rest) = Self.split(label)
            HStack(spacing: 5) {
                if !verb.isEmpty { Text(verb).font(font).foregroundStyle(Ink.muted).fixedSize() }
                FileTypeIcon(path: filePath, size: iconSize)
                Text(rest).font(font).foregroundStyle(Ink.text).lineLimit(1).truncationMode(.middle)
            }
        }
    }
}
