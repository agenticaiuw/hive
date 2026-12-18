import AppKit
import Foundation
import SwiftUI
// MARK: - Pages
private struct RuleUsageSheet: View {
    @ObservedObject var s: IdeStore
    let rule: RuleItem; let close: () -> Void
    var body: some View {
        let key = "rule:\(rule.id)", loading = s.usageLoading.contains(key)
        let events = (s.usageCache[key] ?? []).sorted { ($0.kind == "shown" ? 1 : 0, -$0.at) < ($1.kind == "shown" ? 1 : 0, -$1.at) }
        let exp = max(rule.exposures, rule.hits)
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Text("R\(rule.id)").font(mono(12)).foregroundStyle(Ink.faint)
                Tag(text: IdeStore.scopeName(rule.scope)).fixedSize()
                Tag(text: "\(rule.acks) ack\(rule.acks == 1 ? "" : "s") · \(exp) shown", color: rule.acks > 0 ? Ink.good : Ink.muted, fill: rule.acks > 0 ? Ink.goodBg : Ink.hover).fixedSize()
                if rule.fails > 0 { Tag(text: "\(rule.fails) fail\(rule.fails == 1 ? "" : "s")", color: Ink.alert, fill: Ink.alertBg).fixedSize() }
                Spacer()
                RuleNotUsefulButton { s.overrideRule(rule.id) }
                Button("Done", action: close).buttonStyle(Pill())
            }
            Text(rule.text).font(inter(13.5)).foregroundStyle(Ink.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            Hair()
            if loading && events.isEmpty { HStack(spacing: 8) { Spinner(); Text("Loading usage history…").font(inter(12.5)).foregroundStyle(Ink.faint) } }
            else if events.isEmpty { Text("No detailed usage context recorded yet.").font(inter(12.5)).foregroundStyle(Ink.faint) }
            else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(events.prefix(40).enumerated()), id: \.element.id) { idx, ev in
                            if idx > 0 { Hair() }
                            HStack(alignment: .top, spacing: 8) {
                                let ok = ev.kind == "ack" || ev.kind == "check" || ev.kind == "influence" || ev.kind == "influenced", bad = ev.kind == "fail"
                                Tag(text: ev.kind, color: ok ? Ink.good : (bad ? Ink.alert : Ink.muted), fill: ok ? Ink.goodBg : (bad ? Ink.alertBg : Ink.hover)).fixedSize()
                                VStack(alignment: .leading, spacing: 3) {
                                    Text([ev.sessionTitle.isEmpty ? (ev.taskId > 0 ? "Session #\(ev.taskId)" : ev.trigger) : ev.sessionTitle, ev.trigger, ev.at > 0 ? IdeStore.ago(s.now, ev.at) : ""].filter { !$0.isEmpty }.joined(separator: " · ")).font(inter(12.5, .medium)).foregroundStyle(Ink.text)
                                    if !ev.defaultAction.isEmpty || !ev.changedTo.isEmpty {
                                        Text("Would have: \(ev.defaultAction) → Changed to: \(ev.changedTo)").font(inter(12)).foregroundStyle(Ink.honey).fixedSize(horizontal: false, vertical: true)
                                    } else if !ev.note.isEmpty {
                                        Text(ev.note).font(inter(12)).foregroundStyle(Ink.muted).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                                Spacer(minLength: 4)
                                if ev.taskId > 0 && ev.logId > 0 { Button("Open ›") { close(); s.open(task: ev.taskId, focusLogId: ev.logId) }.buttonStyle(Pill()).fixedSize() }
                            }.padding(.vertical, 9)
                        }
                    }
                }
            }
            Spacer(minLength: 0)
        }.padding(18).frame(width: 560, height: 480, alignment: .topLeading).background(Ink.bg)
    }
}

private struct RuleNotUsefulButton: View {
    let tap: () -> Void; @State private var over = false
    var body: some View {
        Button(action: tap) {
            Text("Not useful").font(inter(11, .medium)).foregroundStyle(over ? Ink.honey : Ink.faint)
                .padding(.horizontal, 7).padding(.vertical, 2).background(over ? Ink.honeyBg : Color.clear, in: Capsule()).contentShape(Capsule())
        }.buttonStyle(HandPlain()).onHover { over = $0 }.help("Flag rule as noisy or not useful")
    }
}

struct RulesPage: View {
    @ObservedObject var s: IdeStore
    @State private var confirm: Int? = nil
    @State private var selectedScope: String? = nil
    @State private var query = ""
    @State private var expandedRefs: Set<Int> = []
    @State private var sortBy = "default"
    @State private var showComposer = false
    @State private var showAutoAllows = false
    @State private var inspectedRule: RuleItem? = nil
    private static let sortModes: [(id: String, label: String)] = [
        ("default", "Default"), ("shown", "Most shown"), ("acked", "Most acked"),
        ("noise", "0-ack noise"), ("unused", "Unused"), ("failed", "Failed"), ("newest", "Newest")
    ]
    private var sortLabel: String { Self.sortModes.first { $0.id == sortBy }?.label ?? "Default" }

    init(s: IdeStore) { self.s = s; _query = State(initialValue: s.searchResult) }
    private var activeRules: [RuleItem] { s.rules.filter { !$0.isExtension } }
    private var scopeSummary: [(scope: String, count: Int)] { Self.scopeSummary(activeRules) }
    private var effectiveScope: String? {
        guard let sc = selectedScope, scopeSummary.contains(where: { $0.scope == sc }) else { return nil }
        return sc
    }
    private var groups: [(scope: String, rules: [RuleItem])] { Self.organize(activeRules, scope: effectiveScope, query: query, sortBy: sortBy) }
    private var addPrompt: String {
        guard let sc = effectiveScope, !sc.isEmpty else { return "Something Hive should always do" }
        return "Add a rule for \(IdeStore.scopeName(sc))"
    }

    static func scopeSummary(_ rules: [RuleItem]) -> [(scope: String, count: Int)] {
        Dictionary(grouping: rules, by: { IdeStore.rootScope($0.scope) }).map { ($0.key, $0.value.count) }.sorted { a, b in
            if a.0.isEmpty != b.0.isEmpty { return a.0.isEmpty }
            if a.1 != b.1 { return a.1 > b.1 }
            return IdeStore.scopeName(a.0).localizedCaseInsensitiveCompare(IdeStore.scopeName(b.0)) == .orderedAscending
        }
    }

    static func organize(_ rules: [RuleItem], scope: String?, query: String, sortBy: String = "default") -> [(scope: String, rules: [RuleItem])] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let filtered = rules.filter { r in
            if let sc = scope, IdeStore.rootScope(r.scope) != sc && r.scope != sc { return false }
            if q.isEmpty { return true }
            return r.text.lowercased().contains(q)
                || IdeStore.scopeName(r.scope).lowercased().contains(q)
                || r.scope.lowercased().contains(q)
                || "r\(r.id)".contains(q)
                || r.codeRefs.contains { $0.label.lowercased().contains(q) }
        }
        let sortList: ([RuleItem]) -> [RuleItem] = { items in
            items.sorted { a, b in
                let (ea, eb) = (max(a.exposures, a.hits), max(b.exposures, b.hits))
                switch sortBy {
                case "shown": return ea != eb ? ea > eb : a.acks > b.acks
                case "acked": return a.acks != b.acks ? a.acks > b.acks : ea > eb
                case "noise":
                    let (na, nb) = (a.acks == 0 && !a.isGuardrail ? ea : -1, b.acks == 0 && !b.isGuardrail ? eb : -1)
                    return na != nb ? na > nb : a.overrides > b.overrides
                case "unused":
                    let (ua, ub) = (ea == 0 && a.acks == 0 ? 1 : 0, eb == 0 && b.acks == 0 ? 1 : 0)
                    return ua != ub ? ua > ub : a.id > b.id
                case "failed": return a.fails != b.fails ? a.fails > b.fails : a.overrides > b.overrides
                case "newest": return a.id > b.id
                default: return a.id < b.id
                }
            }
        }
        let rootCounts = Dictionary(grouping: filtered, by: { IdeStore.rootScope($0.scope) }).mapValues(\.count)
        return Dictionary(grouping: filtered, by: \.scope).map { ($0.key, sortList($0.value)) }.sorted { a, b in
            if a.0.isEmpty != b.0.isEmpty { return a.0.isEmpty }
            let (ra, rb) = (IdeStore.rootScope(a.0), IdeStore.rootScope(b.0))
            if ra != rb {
                let (ca, cb) = (rootCounts[ra] ?? 0, rootCounts[rb] ?? 0)
                if ca != cb { return ca > cb }
                return IdeStore.scopeName(ra).localizedCaseInsensitiveCompare(IdeStore.scopeName(rb)) == .orderedAscending
            }
            return a.0.localizedCaseInsensitiveCompare(b.0) == .orderedAscending
        }
    }

    private func scopeTab(_ title: String, _ count: Int, _ active: Bool, _ tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    Text(title).font(inter(12, active ? .semibold : .medium)).foregroundStyle(active ? Ink.honey : Ink.faint)
                    Text("\(count)").font(inter(11)).foregroundStyle(active ? Ink.honey.opacity(0.8) : Ink.faint.opacity(0.65))
                }.frame(height: 30)
                Rectangle().fill(active ? Ink.honey : Color.clear).frame(height: 2)
            }.contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }

    private func ruleCard(_ r: RuleItem) -> some View {
        let trigs = r.triggers.filter { $0 != "always" }, hasCheck = !r.checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let refs = r.codeRefs, refsOpen = expandedRefs.contains(r.id)
        let exp = max(r.exposures, r.hits), usageOpen = inspectedRule?.id == r.id
        let flags = (trigs + [r.isGuardrail ? "guardrail" : "", r.noisy ? (r.overrides > 0 ? "noisy (\(r.overrides))" : "noisy") : "", r.fails > 0 ? "\(r.fails) fail\(r.fails == 1 ? "" : "s")" : ""]).filter { !$0.isEmpty }.joined(separator: " · ")
        let usageLabel: String = (r.acks > 0 || exp > 0)
            ? (r.acks > 0 ? "\(r.acks) ack\(r.acks == 1 ? "" : "s") · \(exp) shown ›" : "\(exp) shown ›")
            : (!r.isExtension && !hasCheck && r.fails == 0 ? "unused" : "")
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("R\(r.id)").font(mono(11)).foregroundStyle(Ink.faint).fixedSize()
                Spacer(minLength: 4)
                DeleteButton(armed: confirm == r.id) { if confirm == r.id { s.deleteRule(r.id); confirm = nil } else { confirm = r.id } }.fixedSize()
            }
            Text(r.text).font(inter(13.5)).foregroundStyle(Ink.text).lineSpacing(3).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            Spacer(minLength: 0)
            if !flags.isEmpty || !refs.isEmpty || !usageLabel.isEmpty {
                HStack(spacing: 8) {
                    if !flags.isEmpty {
                        Text(flags).font(inter(11.5)).foregroundStyle(r.fails > 0 ? Ink.alert : r.noisy ? Ink.honey : Ink.faint).lineLimit(1).truncationMode(.tail)
                    }
                    if !refs.isEmpty {
                        Button { if refsOpen { expandedRefs.remove(r.id) } else { expandedRefs.insert(r.id) } } label: {
                            Text("\(refs.count) file\(refs.count == 1 ? "" : "s") \(refsOpen ? "▴" : "▾")").font(inter(11.5, .medium)).foregroundStyle(refsOpen ? Ink.text : Ink.muted)
                        }.buttonStyle(HandPlain()).fixedSize()
                    }
                    Spacer(minLength: 4)
                    if !usageLabel.isEmpty {
                        Button { inspectedRule = r; s.loadUsage(kind: "rule", id: r.id) } label: {
                            Text(usageLabel).font(inter(11.5, .medium)).foregroundStyle(usageOpen ? Ink.text : (r.acks == 0 && r.unusedNoise ? Ink.honey : Ink.muted))
                                .padding(.horizontal, 7).padding(.vertical, 2).background(usageOpen ? Ink.on : Ink.hover, in: RoundedRectangle(cornerRadius: 6))
                        }.buttonStyle(HandPlain()).fixedSize().help("Inspect sessions where this rule was shown or acknowledged")
                    }
                }
            }
            if refsOpen && !refs.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(refs) { ref in
                        Button { s.openTarget(ref.path, scope: r.scope) } label: {
                            HStack(spacing: 6) {
                                Image(systemName: ref.kind == "tag" ? "tag" : "doc.text").font(.system(size: 10)).foregroundStyle(Ink.faint)
                                Text(ref.label).font(mono(11)).foregroundStyle(Ink.link).lineLimit(1).truncationMode(.head)
                                Spacer(minLength: 0)
                            }.padding(.horizontal, 7).padding(.vertical, 3).background(Ink.hover.opacity(0.6), in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).help("Open \(ref.label)")
                    }
                }.padding(.top, 2)
            }
        }
        .padding(14).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
    }

    private let gridColumns = [GridItem(.adaptive(minimum: 290, maximum: .infinity), spacing: 12, alignment: .top)]
    private static func allowLabel(_ title: String) -> String {
        switch title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "mac_authenticate": return "Mac admin password"
        case "delete_apple": return "Delete Apple Calendar / Reminder"
        default: return title.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    var body: some View {
        PageColumn(maxWidth: 1120) {
            HStack(spacing: 8) {
                Text("Rules").font(inter(14, .semibold)).foregroundStyle(Ink.text)
                if !activeRules.isEmpty { Badge(count: activeRules.count) }
                Spacer(minLength: 8)
                FilterField(prompt: "Filter…", text: $query).frame(width: 190)
                Menu {
                    Picker("Sort", selection: $sortBy) { ForEach(Self.sortModes, id: \.id) { Text($0.label).tag($0.id) } }.pickerStyle(.inline)
                } label: {
                    HStack(spacing: 4) { Text("Sort: \(sortLabel)").font(inter(12, .medium)); Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)) }
                        .foregroundStyle(sortBy == "default" ? Ink.muted : Ink.honey).padding(.horizontal, 9).frame(height: 28)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                Button(showComposer ? "Cancel" : "+ New") { showComposer.toggle() }.buttonStyle(Pill(primary: !showComposer))
            }.padding(.bottom, showComposer ? 10 : 4)
            if showComposer {
                HStack(spacing: 8) {
                    Field(prompt: addPrompt, text: $s.ruleInput) { s.addRule(scope: effectiveScope ?? ""); showComposer = false }
                    Field(prompt: "Check command (optional)", text: $s.ruleCheck) { s.addRule(scope: effectiveScope ?? ""); showComposer = false }.frame(width: 220)
                    Button("Add") { s.addRule(scope: effectiveScope ?? ""); showComposer = false }.buttonStyle(Pill(primary: true))
                }.padding(10).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line)).padding(.bottom, 8)
            }
            if scopeSummary.count > 1 {
                VStack(spacing: 0) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 16) {
                            scopeTab("All", activeRules.count, effectiveScope == nil) { selectedScope = nil; confirm = nil }
                            ForEach(scopeSummary, id: \.scope) { item in
                                scopeTab(IdeStore.scopeName(item.scope), item.count, effectiveScope == item.scope) {
                                    selectedScope = effectiveScope == item.scope ? nil : item.scope; confirm = nil
                                }
                            }
                        }
                    }
                    Hair()
                }.padding(.bottom, 10)
            }
            if !s.autoAllows.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Button { showAutoAllows.toggle() } label: {
                        HStack(spacing: 6) {
                            Text("Auto-approved permissions · \(s.autoAllows.count)").font(inter(12, .medium)).foregroundStyle(Ink.muted)
                            Image(systemName: showAutoAllows ? "chevron.up" : "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.faint)
                        }.padding(.vertical, 4).contentShape(Rectangle())
                    }.buttonStyle(HandPlain())
                    if showAutoAllows {
                        Card {
                            ForEach(Array(s.autoAllows.enumerated()), id: \.element.id) { i, item in
                                if i > 0 { Hair() }
                                HStack(spacing: 8) {
                                    Text(Self.allowLabel(item.title)).font(inter(12.5, .medium)).foregroundStyle(Ink.text)
                                    if !item.scope.isEmpty { Text(item.scope).font(mono(11)).foregroundStyle(Ink.faint) }
                                    Spacer()
                                    Button("Ask again") { s.revokeAutoAllow(item.id) }.buttonStyle(Pill())
                                }.padding(.horizontal, 12).padding(.vertical, 8)
                            }
                        }
                    }
                }.padding(.bottom, 8)
            }
            if groups.isEmpty {
                Text(!query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "No matching rules." : "No agent rules yet.")
                    .font(inter(13.5)).foregroundStyle(Ink.faint).padding(.top, 18)
            }
            ForEach(groups, id: \.scope) { group in
                SectionLabel(text: IdeStore.scopeName(group.scope), count: group.rules.count).padding(.leading, -6)
                LazyVGrid(columns: gridColumns, alignment: .leading, spacing: 12) {
                    ForEach(group.rules) { r in ruleCard(r) }
                }.padding(.bottom, 6)
            }
        }
        .sheet(item: $inspectedRule) { r in RuleUsageSheet(s: s, rule: r) { inspectedRule = nil } }
    }
}

// Hive: inline modeless composer at top, who needs you, who is working, ready to review, always-on, and Digest (Scheduled / Paused / Finished).
private struct HomeComposer: View {
    @ObservedObject var s: IdeStore
    @State private var files: [URL] = []
    @State private var folder = ""
    @State private var focused = false
    @State private var focusToken = 0
    @State private var noQuote: (id: Int, text: String)? = nil
    private var blank: Bool { s.input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty }
    private var expanded: Bool { focused || !s.input.isEmpty || !files.isEmpty || !folder.isEmpty }
    private var choices: [ProviderInfo] { let r = s.providers.filter(\.signedIn); return r.isEmpty ? s.providers : r }
    private var folderSlug: String { folder.isEmpty ? "" : (s.projects.first { $0.path == folder }?.slug ?? (folder as NSString).lastPathComponent.lowercased().replacingOccurrences(of: " ", with: "-")) }
    private func pickFolder() { let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; p.prompt = "Attach"; if p.runModal() == .OK, let u = p.url { folder = u.path; focused = true } }
    private func pickFiles() { let p = NSOpenPanel(); p.canChooseDirectories = false; p.allowsMultipleSelection = true; p.begin { if $0 == .OK { files.append(contentsOf: p.urls); focused = true } } }
    @discardableResult
    private func submit(_ overrideText: String? = nil) -> Bool {
        let raw = overrideText ?? s.input, batch = files, f = folder, slug = folderSlug
        guard !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !batch.isEmpty else { return false }
        let composed = Composer.formatInlineMessage(raw)
        s.selectedChat = nil; s.direct = true; s.attachedPath = f; s.runTarget = f.isEmpty ? "all" : "local"; s.selectedProject = slug
        s.input = ""; files.removeAll { batch.contains($0) }; folder = ""; focused = false
        Task { if !(await s.send(composed, files: batch)) { s.direct = false; s.input = Composer.mergeRestoredDraft(raw, current: s.input); files.insert(contentsOf: batch.filter { !files.contains($0) }, at: 0); folder = f } }
        return true
    }
    var body: some View {
        VStack(spacing: 6) {
            VoiceStatus(target: .composer)
            VStack(spacing: 6) {
                if !files.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) { HStack { ForEach(Array(files.enumerated()), id: \.offset) { i, url in HStack(spacing: 6) { AttachmentPreview(path: url.path, compact: true); Button { files.remove(at: i) } label: { Image(systemName: "xmark") }.buttonStyle(HandPlain()) }.padding(6).background(Ink.hover, in: RoundedRectangle(cornerRadius: 8)) } } }
                }
                HStack(alignment: .bottom, spacing: 8) {
                    IconButton(icon: "plus", help: "Attach pictures or files", tap: pickFiles)
                    VoiceMic(target: .composer)
                    ChatEditor(text: $s.input, pendingQuote: $noQuote, focusToken: focusToken, fontSize: 14.5, submit: { submit($0) }, attach: { files.append($0); focused = true }, attachmentError: { s.statusNote = "Couldn't read picture" })
                        .frame(height: expanded ? 48 : 26)
                        .overlay(alignment: .topLeading) { if s.input.isEmpty { Text("Ask or delegate anything…").font(inter(14.5)).foregroundStyle(Ink.faint).padding(.leading, 5).padding(.top, 2).allowsHitTesting(false) } }
                    Button { _ = submit() } label: { Image(systemName: "arrow.up").font(.system(size: 13, weight: .bold)).foregroundStyle(blank ? Ink.faint : Ink.onHoney).frame(width: 30, height: 30).background(blank ? Ink.on : Ink.honey, in: Circle()) }.buttonStyle(HandPlain()).disabled(blank).help("Send")
                }
                if expanded {
                    HStack(spacing: 8) {
                        let pathLbl = (folder as NSString).abbreviatingWithTildeInPath
                        HStack(spacing: 5) {
                            Button(action: pickFolder) { HStack(spacing: 4) { Image(systemName: folder.isEmpty ? "plus" : "folder").font(.system(size: 10.5, weight: .semibold)); Text(folder.isEmpty ? "Folder" : (pathLbl.count > 30 ? "\(pathLbl.prefix(10))…\(pathLbl.suffix(18))" : pathLbl)).font(inter(12)).lineLimit(1) }.contentShape(Rectangle()) }.buttonStyle(HandPlain()).help(folder.isEmpty ? "Attach a folder for coding" : folder)
                            if !folder.isEmpty { Button { folder = "" } label: { Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)) }.buttonStyle(HandPlain()) }
                        }.foregroundStyle(Ink.muted).padding(.horizontal, 9).frame(height: 24).background(Ink.hover, in: Capsule())
                        if !folder.isEmpty { Button("Audit codebase") { s.selectedChat = nil; s.attachedPath = folder; s.selectedProject = folderSlug; s.runTarget = "local"; s.direct = true; s.page = .chat; s.loadAuditPlan() }.buttonStyle(Pill()) }
                        Menu {
                            Picker("AI", selection: $s.provider) { ForEach(choices) { Text($0.label).tag($0.id) } }.pickerStyle(.inline)
                            Picker("Model", selection: Binding(get: { s.activeModel }, set: { s.model = ($0 == s.defaultModel ? "" : $0) })) { ForEach(s.modelChoices, id: \.self) { Text(Composer.modelOptionLabel($0, defaultModel: s.defaultModel)).tag($0) } }.pickerStyle(.inline)
                        } label: { HStack(spacing: 4) { Image(systemName: "slider.horizontal.3").font(.system(size: 11)); Text([s.currentProvider?.label ?? (s.provider.isEmpty ? "Provider" : s.provider.capitalized), s.activeModel].filter { !$0.isEmpty }.joined(separator: " · ")).font(inter(12)) }.foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 24).background(Ink.hover, in: Capsule()) }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                        Menu {
                            Picker("Effort", selection: Binding(get: { s.activeEffort.isEmpty ? "default" : s.activeEffort }, set: { s.effort = ($0 == s.defaultEffort ? "default" : $0) })) { ForEach(s.efforts(for: s.provider, model: s.activeModel), id: \.self) { Text(Composer.effortOptionLabel($0, defaultEffort: s.defaultEffort)).tag($0) } }.pickerStyle(.inline)
                        } label: { HStack(spacing: 4) { Image(systemName: "gauge.medium").font(.system(size: 11)); Text(Composer.effortLabel(s.activeEffort)).font(inter(12)) }.foregroundStyle(Ink.muted).padding(.horizontal, 8).frame(height: 24).background(Ink.hover, in: Capsule()) }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                        Spacer()
                    }.padding(.leading, 4)
                }
            }.padding(.horizontal, 12).padding(.vertical, 9).background(Ink.card, in: RoundedRectangle(cornerRadius: 20)).overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(expanded ? Ink.honey.opacity(0.45) : Ink.strong)).onTapGesture { focused = true; focusToken += 1 }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSText.didBeginEditingNotification)) { if $0.object is ChatTextView { focused = true } }
        .onReceive(NotificationCenter.default.publisher(for: NSText.didEndEditingNotification)) { if $0.object is ChatTextView { focused = false } }
        .onReceive(NotificationCenter.default.publisher(for: .init("hive.focusComposer"))) { _ in focused = true; focusToken += 1 }
        .padding(.bottom, 6)
    }
}

struct AgentsPage: View {
    @ObservedObject var s: IdeStore
    @State private var digest = false
    @State private var hidReceiptAt: Int64 = 0
    @State private var expandedSummaryId: Int? = nil
    private func isScheduled(_ t: TaskItem) -> Bool {
        guard IdeStore.pending.contains(t.status) else { return false }
        return t.progress.localizedCaseInsensitiveContains("[scheduled]")
            || (t.status == "queued" && (t.progress.localizedCaseInsensitiveContains("queued on always-on") || t.progress.localizedCaseInsensitiveContains("auto-retry") || t.need.localizedCaseInsensitiveContains("auto-resum")))
    }
    private func scheduleLabel(_ t: TaskItem) -> String {
        let p = t.progress.replacingOccurrences(of: #"^\[(?:scheduled|queued)\]\s*"#, with: "", options: [.regularExpression, .caseInsensitive]).trimmingCharacters(in: .whitespacesAndNewlines)
        if let r = "\(t.progress) \(t.need)".range(of: #"(?:in|after)\s+(\d+)\s*m"#, options: [.regularExpression, .caseInsensitive]),
           let mins = Int(String("\(t.progress) \(t.need)"[r]).filter(\.isNumber)), t.updated > 0 {
            let target = t.updated + Int64(mins) * 60_000
            if target > s.now {
                let d = Date(timeIntervalSince1970: Double(target) / 1000.0)
                let f = DateFormatter(); f.dateFormat = Calendar.current.isDateInToday(d) ? "h:mm a" : "MMM d, h:mm a"
                return "Runs \(f.string(from: d))"
            }
        }
        return p.isEmpty ? "Scheduled" : p
    }
    var body: some View {
        let sessions = s.sessions
        let userSessions = sessions.filter { !$0.focus.isBackgroundService }
        let needs = sessions.filter { $0.focus.status == "needs" }, working = userSessions.filter { $0.focus.status == "working" }
        let allDone = userSessions.filter { $0.focus.status == "done" }
        let readyToReview = allDone.filter { !s.isDoneReviewed($0.focus) }, archivedDone = allDone.filter { s.isDoneReviewed($0.focus) }
        let waitingAll = userSessions.filter { IdeStore.pending.contains($0.focus.status) }
        let scheduled = waitingAll.filter { isScheduled($0.focus) }, paused = waitingAll.filter { !isScheduled($0.focus) }
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                HomeComposer(s: s)
                lifePlanCard
                if !s.approvals.isEmpty || !needs.isEmpty {
                    SectionLabel(text: "Needs You")
                    ForEach(s.approvals) { ApprovalCard(a: $0, s: s) }
                    ForEach(needs) { agentRow($0.focus) }
                }
                if !working.isEmpty {
                    SectionLabel(text: "Active Now")
                    ForEach(working) { agentRow($0.focus) }
                }
                if !readyToReview.isEmpty {
                    SectionLabel(text: "Ready to Review")
                    ForEach(readyToReview) { reviewRow($0.focus) }
                }
                if !s.alwaysOnAgents.isEmpty {
                    SectionLabel(text: "System Services · Always-On")
                    Card {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(s.alwaysOnAgents.enumerated()), id: \.element.id) { idx, a in
                                if idx > 0 { Hair() }
                                HStack(spacing: 10) {
                                    let live = a.status != "paused"
                                    Circle().fill(live ? Ink.good : Ink.faint).frame(width: 7, height: 7).padding(.leading, 4)
                                    VStack(alignment: .leading, spacing: 2) {
                                        HStack(spacing: 6) {
                                            Text(a.name).font(inter(13, .medium)).foregroundStyle(Ink.text)
                                            Tag(text: a.statusLabel, color: live ? Ink.good : Ink.muted, fill: live ? Ink.goodBg : Ink.hover).fixedSize()
                                        }
                                        let meta = [a.lastRunAt > 0 ? "Last pass \(IdeStore.ago(s.now, a.lastRunAt))" : "Watching live", a.pendingEvents > 0 ? "\(a.pendingEvents) queued" : "", a.openGaps > 0 ? "\(a.openGaps) open gap\(a.openGaps == 1 ? "" : "s")" : "", a.summary].filter { !$0.isEmpty }.joined(separator: " · ")
                                        Text(meta).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
                                    }
                                    Spacer(minLength: 6)
                                    if a.activeTaskId > 0 { Button("Open ›") { s.open(task: a.activeTaskId) }.buttonStyle(Pill()).fixedSize() }
                                    else { Button("Activity ›") { s.kbViewTab = "agents"; s.lifeViewRev += 1; s.show(.knowledge) }.buttonStyle(Pill()).fixedSize() }
                                }.padding(.horizontal, 12).padding(.vertical, 9)
                            }
                        }
                    }
                }
                if s.approvals.isEmpty && needs.isEmpty && working.isEmpty && readyToReview.isEmpty && s.alwaysOnAgents.isEmpty {
                    Text("No active tasks").font(inter(14)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.top, 14)
                }
                digestFooter(scheduled: scheduled, paused: paused, done: archivedDone)
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 24).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
        .onAppear {
            if s.selectedChat != nil || s.direct {
                s.selectedChat = nil; s.direct = false; s.attachedPath = ""; s.runTarget = "all"
                s.suppressingDraftSave = true; s.input = s.draft(for: "chat:new"); s.suppressingDraftSave = false
            }
        }
    }

    @ViewBuilder private var lifePlanCard: some View {
        let lp = s.lifePlanner, pending = lp.pendingItems, applied = lp.appliedItems
        let showApplied = !applied.isEmpty && lp.appliedAt > hidReceiptAt && (s.now - lp.appliedAt) < 86_400_000
        if lp.mode != "off" && (lp.running || !pending.isEmpty || showApplied) {
            SectionLabel(text: "Life Coach")
            Card {
                HStack(spacing: 10) {
                    Image(systemName: "calendar").font(.system(size: 13.5)).foregroundStyle(Ink.honey)
                    if lp.running {
                        Spinner()
                        Text("Preparing tomorrow & upcoming focus…").font(inter(12.5)).foregroundStyle(Ink.muted)
                        Spacer()
                    } else if !pending.isEmpty {
                        let calN = pending.filter { $0.kind == "calendar" }.count, remN = pending.filter { $0.kind != "calendar" }.count
                        Text("Tomorrow ready · \(calN) block\(calN == 1 ? "" : "s"), \(remN) reminder\(remN == 1 ? "" : "s")").font(inter(13, .medium)).lineLimit(1)
                        Spacer()
                        Button("Review ›") { s.lifeViewTab = "plan"; s.searchResult = "coach"; s.lifeViewRev += 1; s.show(.knowledge) }.buttonStyle(Pill())
                        Button("Dismiss") { s.dismissLifePlan() }.buttonStyle(Pill())
                    } else if showApplied {
                        let calN = applied.filter { $0.kind == "calendar" }.count, remN = applied.filter { $0.kind != "calendar" }.count
                        Text("Synced \(calN) block\(calN == 1 ? "" : "s") & \(remN) reminder\(remN == 1 ? "" : "s")").font(inter(13, .medium)).foregroundStyle(Ink.muted).lineLimit(1)
                        Spacer()
                        Button("Check-In ›") { s.lifeViewTab = "plan"; s.searchResult = "coach"; s.lifeViewRev += 1; s.show(.knowledge) }.buttonStyle(Pill())
                        Button("Undo") { s.undoLifePlan() }.buttonStyle(Pill())
                        Button { hidReceiptAt = lp.appliedAt } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain())
                    }
                }.padding(.horizontal, 14).padding(.vertical, 10)
            }
        }
    }

    @ViewBuilder private func digestFooter(scheduled: [BoardSession], paused: [BoardSession], done: [BoardSession]) -> some View {
        let parts = [scheduled.isEmpty ? nil : "\(scheduled.count) scheduled", paused.isEmpty ? nil : "\(paused.count) paused", done.isEmpty ? nil : "\(done.count) finished"].compactMap { $0 }
        if !parts.isEmpty {
            VStack(alignment: .leading, spacing: 0) {
                Hair()
                Button { digest.toggle() } label: {
                    HStack {
                        Text(parts.joined(separator: " · ")).font(inter(12.5)).foregroundStyle(Ink.faint)
                        Spacer()
                        Text("Digest \(digest ? "▴" : "▾")").font(inter(12.5, .medium)).foregroundStyle(Ink.muted)
                    }.padding(.vertical, 12).contentShape(Rectangle())
                }.buttonStyle(HandPlain())
                if digest {
                    if !scheduled.isEmpty { SectionLabel(text: "Scheduled"); ForEach(scheduled) { digestRow($0.focus, kind: "scheduled") } }
                    if !paused.isEmpty { SectionLabel(text: "Paused"); ForEach(paused) { digestRow($0.focus, kind: "paused") } }
                    if !done.isEmpty { SectionLabel(text: "Finished"); ForEach(done) { digestRow($0.focus, kind: "done") } }
                }
            }.padding(.top, 24)
        }
    }

    private func rowMeta(_ t: TaskItem, includeDevice: Bool = true) -> String {
        let proj = !t.project.isEmpty && t.project.caseInsensitiveCompare(t.displayTitle) != .orderedSame ? t.project : ""
        return [t.harness, includeDevice ? t.device : "", proj].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    private func digestRow(_ t: TaskItem, kind: String) -> some View {
        let sched = kind == "scheduled", paused = kind == "paused"
        let preview = sched ? scheduleLabel(t) : ([t.outcome, paused ? t.need : "", paused ? t.progress : ""].first { !$0.isEmpty } ?? "")
        return HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        Text(t.displayTitle).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                        if sched { Tag(text: scheduleLabel(t), color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                        Spacer(minLength: 6)
                        Text(rowMeta(t)).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                    }
                    if !sched && !preview.isEmpty { Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
                }.padding(.vertical, 6).frame(minHeight: 36).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(preview.isEmpty ? t.displayTitle : preview)
            if sched || paused {
                Button(sched ? "Run now" : "Resume") { s.resumeTask(t.id) }.buttonStyle(Pill()).help(sched ? "Run scheduled task now" : "Resume agent")
                Button("Done") { s.settleTask(t.id) }.buttonStyle(Pill()).help("Mark finished")
            }
        }.padding(.horizontal, 10)
    }

    private func reviewRow(_ t: TaskItem) -> some View {
        let preview = [t.outcome, t.progress, t.quote].first { !$0.isEmpty } ?? ""
        return HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                Button { s.open(task: t.id) } label: {
                    HStack(spacing: 6) {
                        Circle().fill(Ink.good).frame(width: 7, height: 7)
                        Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                        Spacer(minLength: 4)
                        if t.unreadUpdates > 0 { Text("\(t.unreadUpdates) new").font(inter(11, .medium)).foregroundStyle(Ink.honey) }
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint)
                    }.contentShape(Rectangle())
                }.buttonStyle(HandPlain()).help("Catch up on what was done")
                if !preview.isEmpty {
                    Button { if preview.count > 80 { expandedSummaryId = t.id } else { s.open(task: t.id) } } label: {
                        Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).help(preview.count > 80 ? "Click to read full summary" : "Open session")
                        .popover(isPresented: Binding(get: { expandedSummaryId == t.id }, set: { if !$0 { expandedSummaryId = nil } }), arrowEdge: .bottom) {
                            VStack(alignment: .leading, spacing: 10) {
                                HStack { Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1); Spacer(); Button("Open ›") { expandedSummaryId = nil; s.open(task: t.id) }.buttonStyle(Pill()) }
                                ScrollView { Text(preview).font(inter(12.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(maxHeight: 240)
                            }.padding(14).frame(width: 420).background(Ink.card)
                        }
                }
                Text(rowMeta(t, includeDevice: false)).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
            }.frame(maxWidth: .infinity, alignment: .leading)
            Button { s.open(task: t.id) } label: { Image(systemName: "arrow.up.right").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint).frame(width: 26, height: 26).background(Ink.hover, in: Circle()) }.buttonStyle(HandPlain()).help("Open full Workspace")
            Button { s.markReviewed(t) } label: { Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).background(Ink.hover, in: Circle()) }.buttonStyle(HandPlain()).help("Mark reviewed")
        }.padding(.horizontal, 12).padding(.vertical, 10).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.good.opacity(0.32)))
    }

    private func agentRow(_ t: TaskItem) -> some View {
        let warn = t.status == "needs", sub = t.title != t.displayTitle ? t.title : "", line = [sub, t.progress, t.lastLog, t.quote].first { !$0.isEmpty } ?? ""
        let showNeed = !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24))), errCard = warn && t.effectiveNeedsIsError
        return HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        if t.status == "working" { Spinner() }
                        Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                        Spacer(minLength: 4)
                        if t.unreadUpdates > 0 { Text("\(t.unreadUpdates) new").font(inter(11, .medium)).foregroundStyle(Ink.honey) }
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint)
                    }
                    if warn {
                        if !t.why.isEmpty { Text(t.why).font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(2) }
                        if showNeed { Text(t.need).font(inter(12.5)).foregroundStyle(Ink.honey).lineLimit(2) }
                        if t.why.isEmpty && t.need.isEmpty { Text("Needs your confirmation").font(inter(12.5)).foregroundStyle(Ink.honey) }
                    } else if !line.isEmpty { Text(line).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
                    Text(rowMeta(t)).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
                }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help("Catch up on progress since last check")
            Button { s.open(task: t.id) } label: { Image(systemName: "arrow.up.right").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint).frame(width: 26, height: 26).background(Ink.hover, in: Circle()) }.buttonStyle(HandPlain()).help("Open full Workspace")
        }.padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
        .background(errCard ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(errCard ? Ink.alertLine : warn ? Ink.honey.opacity(0.42) : Ink.line))
        .contextMenu { if warn || IdeStore.active.contains(t.status) { Button("Retire", role: .destructive) { s.retireTask(t.id, title: t.displayTitle) } } }
    }
}
struct KnowledgePage: View {
    @ObservedObject var s: IdeStore
    @State private var category: String?
    init(s: IdeStore) {
        self.s = s
        let r = s.searchResult
        _category = State(initialValue: ["planner", "life_os", "coach"].contains(r) ? "coach" : (r == "vault" ? "vault" : nil))
    }
    @State private var confirmCred: String? = nil
    @State private var showLearn = false
    @State private var learnFocus = ""
    @State private var learnExclude: Set<String> = []
    @State private var learnProvider = ""
    @State private var learnModel = ""
    @State private var learnEffort = "xhigh"
    private var learnReadyProviders: [ProviderInfo] { let r = s.providers.filter(\.signedIn); return r.isEmpty ? s.providers : r }
    private var activeLearnProvider: String {
        if !learnProvider.isEmpty { return learnProvider }
        return s.providers.first { $0.isDefault && $0.signedIn }?.id ?? learnReadyProviders.first?.id ?? s.provider
    }
    private var activeLearnModel: String {
        if !learnModel.isEmpty { return learnModel }
        return s.providers.first { $0.id == activeLearnProvider }?.defaultModel ?? s.models[activeLearnProvider]?.first ?? ""
    }
    private static let learnExclusions: [(id: String, title: String)] = [
        ("photos", "Photos"), ("finances", "Finances"), ("messages", "Private messages"), ("public_web", "Public web"),
    ]
    @State private var showAddLogin = false
    @State private var lifeLoading = false
    @State private var credQuery = ""
    @State private var loginSite = ""
    @State private var loginUser = ""
    @State private var loginPass = ""
    @State private var savingLogin = false
    @State private var showMacPw = false
    @State private var macPw = ""
    private func kbSegment(_ title: String, active: Bool, count: Int = 0, tap: @escaping () -> Void) -> some View {
        Button(action: tap) {
            HStack(spacing: 5) {
                Text(title).font(inter(12.5, active ? .semibold : .medium)).foregroundStyle(active ? Ink.text : Ink.muted)
                if count > 0 { Text("\(count)").font(inter(11)).foregroundStyle(Ink.faint) }
            }
            .padding(.horizontal, 10).frame(height: 26)
            .background(active ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    kbSegment("Memory", active: category == nil) { s.kbViewTab = "overview"; category = nil; s.lifeViewRev += 1 }
                    kbSegment("Coach", active: category == "coach") { s.lifeViewTab = "plan"; category = "coach"; s.lifeViewRev += 1 }
                    kbSegment("Logins", active: category == "vault", count: s.credentials.count) { category = "vault" }
                }.padding(3).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                Spacer()
                Button("Index My Life") { showLearn.toggle() }.buttonStyle(Pill()).help("Index recurring defaults, playbooks, and habits")
            }.padding(.horizontal, 18).padding(.vertical, 8)
            Hair()
            if showLearn {
                let syncOn = s.knowledgeHealth?.indexLifeEnabled ?? true
                Card {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text("Index My Life").font(inter(15, .semibold))
                            Spacer()
                            Button { s.setIndexLifeContinuous(!syncOn) } label: {
                                HStack(spacing: 5) {
                                    Circle().fill(syncOn ? Ink.good : Ink.faint).frame(width: 6, height: 6)
                                    Text(syncOn ? "Continuous sync: On" : "Continuous sync: Off").font(inter(11.5, .medium)).foregroundStyle(syncOn ? Ink.text : Ink.muted)
                                }.padding(.horizontal, 9).frame(height: 24).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(syncOn ? Ink.good.opacity(0.45) : Ink.line))
                            }.buttonStyle(HandPlain()).handCursor()
                            Button { showLearn = false } label: { Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(Ink.muted) }.buttonStyle(HandPlain())
                        }
                        HStack(spacing: 6) {
                            Text("Exclude:").font(inter(12)).foregroundStyle(Ink.faint)
                            ForEach(Self.learnExclusions, id: \.id) { ex in
                                let off = learnExclude.contains(ex.id)
                                Button { if off { learnExclude.remove(ex.id) } else { learnExclude.insert(ex.id) } } label: {
                                    Text(ex.title).strikethrough(off).font(inter(12, off ? .semibold : .medium))
                                        .foregroundStyle(off ? Ink.alert : Ink.muted)
                                        .padding(.horizontal, 9).frame(height: 24)
                                        .background(off ? Ink.alertBg : Ink.bg, in: Capsule())
                                        .overlay(Capsule().strokeBorder(off ? Ink.alert.opacity(0.45) : Ink.line))
                                }.buttonStyle(HandPlain())
                            }
                        }
                        TextField("Focus or extra exclusions…", text: $learnFocus)
                            .textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                            .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        Text("Read-only. Account numbers, card numbers, and secrets are never stored.")
                            .font(inter(11.5)).foregroundStyle(Ink.muted)
                        HStack(spacing: 8) {
                            let pInfo = s.providers.first { $0.id == activeLearnProvider }
                            let mList = s.models[activeLearnProvider] ?? (activeLearnModel.isEmpty ? [] : [activeLearnModel])
                            let effList = s.efforts(for: activeLearnProvider, model: activeLearnModel)
                            let curEff = effList.contains(learnEffort) ? learnEffort : (effList.last ?? learnEffort)
                            Button("Start indexing") {
                                showLearn = false; let f = learnFocus; learnFocus = ""
                                s.startPersonalAudit(exclude: Array(learnExclude).sorted(), focus: f, continuous: syncOn, provider: activeLearnProvider, model: activeLearnModel, effort: curEff)
                            }.buttonStyle(Pill(primary: true))
                            Menu {
                                Picker("AI", selection: Binding(get: { activeLearnProvider }, set: { v in learnProvider = v; learnModel = "" })) {
                                    ForEach(learnReadyProviders) { Text($0.label).tag($0.id) }
                                }.pickerStyle(.inline)
                                Picker("Model", selection: Binding(get: { activeLearnModel }, set: { learnModel = $0 })) {
                                    ForEach(mList, id: \.self) { Text($0).tag($0) }
                                }.pickerStyle(.inline)
                            } label: {
                                HStack(spacing: 5) { Image(systemName: "slider.horizontal.3").font(.system(size: 11.5)); Text([pInfo?.label ?? activeLearnProvider.capitalized, activeLearnModel].filter { !$0.isEmpty }.joined(separator: " · ")).font(inter(12)) }
                                    .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                            }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                            Menu {
                                Picker("Effort", selection: Binding(get: { curEff }, set: { learnEffort = $0 })) {
                                    ForEach(effList, id: \.self) { Text(Composer.effortLabel($0)).tag($0) }
                                }.pickerStyle(.inline)
                            } label: {
                                HStack(spacing: 4) { Image(systemName: "gauge.medium").font(.system(size: 11.5)); Text(Composer.effortLabel(curEff)).font(inter(12)) }
                                    .foregroundStyle(Ink.muted).padding(.horizontal, 10).frame(height: 28).background(Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                            }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                            Button("Close") { showLearn = false }.buttonStyle(Pill())
                        }
                    }.padding(14)
                }.padding(.horizontal, 18).padding(.top, 10)
            }
            if category == "vault" {
                PageColumn(maxWidth: 880) {
                    HStack {
                        SectionLabel(text: "Saved Logins & Mac Password", count: s.credentials.count).padding(.leading, -6)
                        Spacer()
                        Button(showAddLogin ? "Cancel" : "+ Add login") { showAddLogin.toggle() }.buttonStyle(Pill())
                    }
                    Card {
                        VStack(alignment: .leading, spacing: 0) {
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Circle().fill(s.macPasswordSaved ? Ink.good : Ink.faint).frame(width: 7, height: 7)
                                        Text("Mac login password").font(inter(14, .medium))
                                    }
                                    Text(s.macPasswordSaved ? "Saved in macOS Keychain for blind authentication." : "Save in macOS Keychain for blind authentication.").font(inter(12)).foregroundStyle(Ink.muted)
                                }
                                Spacer()
                                Button(showMacPw ? "Cancel" : (s.macPasswordSaved ? "Update" : "Save password")) { showMacPw.toggle(); macPw = "" }.buttonStyle(Pill())
                                if s.macPasswordSaved { Button("Remove") { s.deleteMacPassword() }.buttonStyle(Pill()) }
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                            if showMacPw {
                                Hair()
                                HStack(spacing: 8) {
                                    SecureField("Mac login password (stored in macOS Keychain only)", text: $macPw).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    Button("Save to Keychain") { let pw = macPw; macPw = ""; if s.saveMacPassword(pw) { showMacPw = false } }.buttonStyle(Pill(primary: true)).disabled(macPw.isEmpty)
                                }.padding(.horizontal, 14).padding(.vertical, 10)
                            }
                            if showAddLogin {
                                Hair()
                                VStack(spacing: 8) {
                                    HStack(spacing: 8) {
                                        TextField("Website (e.g. github.com)", text: $loginSite).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                        TextField("Username or email", text: $loginUser).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    }
                                    HStack(spacing: 8) {
                                        SecureField("Password (encrypted; never shown to agents)", text: $loginPass).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                        Button(savingLogin ? "Saving…" : "Save login") {
                                            let (st, us, pw) = (loginSite, loginUser, loginPass); savingLogin = true; loginPass = ""
                                            Task { if await s.addCredential(site: st, username: us, password: pw) { loginSite = ""; loginUser = ""; showAddLogin = false }; savingLogin = false }
                                        }.buttonStyle(Pill(primary: true)).disabled(savingLogin || loginSite.trimmingCharacters(in: .whitespaces).isEmpty || loginPass.isEmpty)
                                    }
                                }.padding(.horizontal, 14).padding(.vertical, 10)
                            }
                            if !s.credentials.isEmpty {
                                let cq = credQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                                let matched = cq.isEmpty ? s.credentials : s.credentials.filter { $0.site.lowercased().contains(cq) || $0.username.lowercased().contains(cq) || $0.label.lowercased().contains(cq) }
                                Hair()
                                HStack(spacing: 8) {
                                    TextField("Filter \(s.credentials.count) saved logins…", text: $credQuery).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 30).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    if matched.count > 80 { Text("Showing 80 of \(matched.count)").font(inter(11.5)).foregroundStyle(Ink.faint) }
                                }.padding(.horizontal, 14).padding(.vertical, 9)
                                ForEach(matched.prefix(80)) { c in
                                    Hair()
                                    HStack(spacing: 12) {
                                        if c.kind == "card" { Text(c.label).font(inter(14, .medium)).frame(width: 170, alignment: .leading); Text("\(c.brand) •••• \(c.last4)").font(inter(13.5)).foregroundStyle(Ink.muted); Spacer() }
                                        else {
                                            Text(c.site).font(inter(14, .medium)).frame(width: 210, alignment: .leading).lineLimit(1)
                                            Text(c.username.isEmpty ? "(no username)" : c.username).font(inter(13.5)).foregroundStyle(Ink.muted).lineLimit(1)
                                            Spacer()
                                            DeleteButton(armed: confirmCred == c.id) { if confirmCred == c.id { s.removeCredential(c); confirmCred = nil } else { confirmCred = c.id } }
                                        }
                                    }.padding(.horizontal, 14).padding(.vertical, 9)
                                }
                            }
                        }
                    }
                }
            } else {
                ZStack {
                    TaskDashboard(id: category == "coach" ? 0 : -1, version: s.lifeViewRev, loading: $lifeLoading)
                    if lifeLoading { Spinner() }
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }
}

// Add-ons hub: Installed · Custom · Discover (including Browser Meta-extensions migrated out of Rules).
struct AppsPage: View {
    @ObservedObject var s: IdeStore
    @State private var tab = 0
    @State private var confirm: String? = nil
    @State private var confirmRule: Int? = nil
    @State private var query = ""
    @State private var selected: AppItem? = nil
    private var browserMods: [RuleItem] { s.rules.filter(\.isExtension) }
    private var marketSlugs: Set<String> { Set((s.market ?? []).map(\.slug)) }
    private var customApps: [AppItem] { s.apps.filter { $0.tweakable && !marketSlugs.contains($0.slug) } }
    private func note(_ text: String) -> some View { Text(text).font(inter(13.5)).foregroundStyle(Ink.faint).padding(.horizontal, 14).frame(height: 52) }
    private func seg(_ title: String, _ count: Int, _ idx: Int) -> some View {
        Button { tab = idx } label: {
            HStack(spacing: 5) {
                Text(title).font(inter(12.5, tab == idx ? .semibold : .medium)).foregroundStyle(tab == idx ? Ink.text : Ink.muted)
                if count > 0 { Text("\(count)").font(inter(11)).foregroundStyle(Ink.faint) }
            }.padding(.horizontal, 10).frame(height: 26).background(tab == idx ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
    private func row(_ a: AppItem, preview: Bool = false, @ViewBuilder actions: () -> some View) -> some View {
        HStack(alignment: .top, spacing: 12) {
            if preview, !a.previewUrl.isEmpty {
                AsyncImage(url: URL(string: a.previewUrl)) { img in img.resizable().aspectRatio(contentMode: .fill) } placeholder: { Color(Ink.hover) }
                    .frame(width: 176, height: 99, alignment: .top).clipped().background(Ink.bg)
                    .clipShape(RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            } else { Image(systemName: a.kind == "interface" ? "slider.horizontal.3" : "square.grid.2x2").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24, height: 24) }
            VStack(alignment: .leading, spacing: 5) {
                Text(a.name).font(inter(14, .medium)).lineLimit(1)
                if !a.description.isEmpty { Text(a.description).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2) }
                if !a.tags.isEmpty { HStack(spacing: 5) { ForEach(a.tags, id: \.self) { Tag(text: $0) } } }
            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle()).onTapGesture { selected = a }.handCursor()
            actions()
        }.padding(.horizontal, 14).padding(.vertical, 12)
    }
    private func modRow(_ r: RuleItem) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "puzzlepiece.extension").font(.system(size: 15)).foregroundStyle(Ink.honey).frame(width: 24, height: 24)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Tag(text: "Browser Mod", color: Ink.honey, fill: Ink.honeyBg).fixedSize()
                    if !r.scope.isEmpty { Tag(text: IdeStore.scopeName(r.scope)).fixedSize() }
                }
                Text(r.text).font(inter(13)).foregroundStyle(Ink.text).lineLimit(2)
            }.frame(maxWidth: .infinity, alignment: .leading)
            DeleteButton(armed: confirmRule == r.id) { if confirmRule == r.id { s.deleteRule(r.id); confirmRule = nil } else { confirmRule = r.id } }
        }.padding(.horizontal, 14).padding(.vertical, 11)
    }
    var body: some View {
        PageColumn(maxWidth: 920) {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    seg("Installed", s.apps.count + browserMods.count, 0)
                    seg("Custom", customApps.count + browserMods.count, 1)
                    seg("Discover", (s.market ?? []).count, 2)
                }.padding(3).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                Spacer()
                if tab == 2 {
                    FilterField(prompt: "Search add-ons & interfaces…", text: $query).frame(width: 240)
                    Button("Scout Open-Source Tools") { s.scoutOssAddons() }.buttonStyle(Pill(primary: true)).help("Have an agent discover and package open-source tools as Hive Add-ons")
                } else {
                    if tab == 1 {
                        Button("+ Build with Agent") { s.show(.agents); NotificationCenter.default.post(name: .init("hive.focusComposer"), object: nil) }.buttonStyle(Pill(primary: true))
                    }
                    Button("Import add-on…") { s.importApp() }.buttonStyle(Pill())
                }
            }.padding(.vertical, 8)
            if tab == 0 || tab == 1 {
                let list = tab == 0 ? s.apps : customApps
                Card {
                    if list.isEmpty && browserMods.isEmpty { note(tab == 0 ? "No add-ons installed yet. Explore Discover to install one." : "No custom add-ons or browser mods yet.") }
                    ForEach(Array(list.enumerated()), id: \.element.id) { i, a in
                        if i > 0 { Hair() }
                        row(a) {
                            Button("Open") { s.openApp(a.slug) }.buttonStyle(Pill())
                            if a.tweakable { Button("Tweak with Agent") { s.tweakApp(a.slug) }.buttonStyle(Pill()) }
                            Button("Share / Export") { s.exportApp(a.slug) }.buttonStyle(Pill())
                            DeleteButton(armed: confirm == a.slug) { if confirm == a.slug { s.deleteApp(a.slug); confirm = nil } else { confirm = a.slug } }
                        }
                    }
                    ForEach(Array(browserMods.enumerated()), id: \.element.id) { i, r in
                        if !list.isEmpty || i > 0 { Hair() }
                        modRow(r)
                    }
                }
            } else {
                Card {
                    let found = s.market ?? []
                    if found.isEmpty { note(s.market == nil ? "Looking…" : "Nothing matches yet.") }
                    ForEach(Array(found.enumerated()), id: \.element.id) { i, a in
                        if i > 0 { Hair() }
                        row(a, preview: true) {
                            if a.votes > 0 { Text("▲ \(a.votes)").font(inter(12)).foregroundStyle(Ink.faint) }
                            if s.apps.contains(where: { $0.slug == a.slug }) { Tag(text: "Installed", color: Ink.good, fill: Ink.goodBg) } else { Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill()) }
                        }
                    }
                }
            }
        }
        .task(id: query) {
            try? await Task.sleep(for: .milliseconds(query.isEmpty ? 0 : 250))
            if !Task.isCancelled { s.searchMarket(query) }
        }
        .sheet(item: $selected) { a in
            let installed = s.apps.contains(where: { $0.slug == a.slug })
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    HStack {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(a.name).font(inter(18, .semibold))
                            if !a.tags.isEmpty { HStack(spacing: 5) { ForEach(a.tags, id: \.self) { Tag(text: $0) } } }
                        }
                        Spacer()
                        if installed { Button("Open") { selected = nil; s.openApp(a.slug) }.buttonStyle(Pill(primary: true)) }
                        else { Button("Install") { s.installAddon(a.slug); selected = nil }.buttonStyle(Pill(primary: true)) }
                        Button("Done") { selected = nil }.buttonStyle(Pill())
                    }
                    if !a.previewUrl.isEmpty {
                        AsyncImage(url: URL(string: a.previewUrl)) { img in img.resizable().aspectRatio(contentMode: .fit) } placeholder: { Color(Ink.hover) }
                            .frame(maxWidth: .infinity, maxHeight: 320).background(Ink.bg).clipShape(RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line))
                    }
                    if !a.description.isEmpty { Text(a.description).font(inter(13.5)).foregroundStyle(Ink.muted).lineSpacing(3) }
                    if !a.howToUse.isEmpty {
                        Text("How to use").font(inter(13, .semibold)).foregroundStyle(Ink.text).padding(.top, 2)
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array(a.howToUse.enumerated()), id: \.offset) { idx, step in
                                Text("\(idx + 1). \(step)").font(inter(13)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }.padding(22)
            }.frame(width: 580, height: 500).background(Ink.bg).preferredColorScheme(.dark)
        }
    }
}

struct DevicesPage: View {
    @ObservedObject var s: IdeStore
    @State private var voice = IdeStore.shared.voiceSettings
    @State private var savingVoice = false
    @State private var revealPair = false
    @State private var showChanges = false
    private func saveVoice(runOn: String? = nil, autoPaste: Bool? = nil) {
        guard !savingVoice else { return }
        savingVoice = true
        Task {
            voice = await s.saveVoiceSettings(runOn: runOn, autoPaste: autoPaste)
            savingVoice = false
        }
    }
    private func icon(_ kind: String) -> String {
        let k = kind.lowercased()
        return k.contains("phone") || k.contains("android") ? "iphone" : k.contains("browser") ? "globe" : k.contains("vm") || k.contains("server") ? "server.rack" : k.contains("win") ? "pc" : k.contains("wear") ? "applewatch" : "laptopcomputer"
    }
    private func devRow<A: View>(_ sym: String, _ title: String, _ detail: String, monoDetail: Bool = false, @ViewBuilder actions: () -> A) -> some View {
        HStack(spacing: 12) {
            Image(systemName: sym).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(inter(14, .medium))
                Text(detail).font(monoDetail ? .system(size: 11.5, design: .monospaced) : inter(12)).foregroundStyle(Ink.faint).lineLimit(monoDetail ? 1 : 3).truncationMode(.middle)
            }
            Spacer()
            actions()
        }.padding(.horizontal, 14).padding(.vertical, 12)
    }
    var body: some View {
        PageColumn {
            SectionLabel(text: "AI Accounts").padding(.leading, -6)
            AccountsCard(s: s)
            SectionLabel(text: "Connect another device").padding(.leading, -6)
            Card {
                devRow("link", "Pairing link", s.pairTicket.isEmpty ? "Starting P2P endpoint…" : (revealPair ? s.pairTicket : "hive://••••#••••"), monoDetail: true) {
                    Button("Copy link") { s.copyPairTicket() }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                    Button(revealPair ? "Hide" : "Reveal") { revealPair.toggle() }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                    Button("New code") { s.loadPairTicket(rotate: true) }.buttonStyle(Pill())
                }
                Hair()
                if s.vmConnected {
                    devRow("cloud", "24/7 Cloud VM", "Connected") { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                } else {
                    devRow("cloud", "24/7 Cloud VM (Free on Oracle)", "Optional always-on server over P2P.") {
                        Button("Deploy to Oracle") {
                            s.copyPairTicket()
                            if let u = URL(string: "https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip") { NSWorkspace.shared.open(u) }
                            s.flash("Pairing link copied — paste it in Oracle Resource Manager and click Create.")
                        }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                        Button("Retry script") {
                            NSPasteboard.general.clearContents(); NSPasteboard.general.setString("curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '\(s.pairTicket)'", forType: .string)
                            s.flash("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens.")
                        }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                    }
                }
            }.onAppear { if s.pairTicket.isEmpty { s.loadPairTicket(rotate: false) } }
            SectionLabel(text: "Voice & Dictation").padding(.leading, -6)
            Card {
                let localReady = VoiceEngine.shared.localReady, vmReady = voice.vmInstalled == true, ready = localReady || vmReady
                let statusText = localReady ? (vmReady ? "Local & Server ready" : "Local ready") : (vmReady ? "Server ready" : "Model not installed")
                let routeControls = HStack(spacing: 6) {
                    filterPill("Local", active: voice.runOn == "local") { saveVoice(runOn: "local") }.disabled(savingVoice)
                    filterPill("Server", active: voice.runOn == "vm") { saveVoice(runOn: "vm") }.disabled(savingVoice)
                    Button { saveVoice(autoPaste: !voice.autoPaste) } label: {
                        HStack(spacing: 5) {
                            Image(systemName: voice.autoPaste ? "checkmark.square.fill" : "square").font(.system(size: 13)).foregroundStyle(voice.autoPaste ? Ink.honey : Ink.faint)
                            Text("Auto-paste").font(inter(12.5, .medium)).foregroundStyle(Ink.text)
                        }.padding(.horizontal, 6).frame(height: 28).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).disabled(savingVoice)
                }
                let voiceInfo = HStack(spacing: 12) {
                    Image(systemName: "mic").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) { Text("Parakeet dictation").font(inter(14, .medium)); Tag(text: ready ? "Ready" : "Not installed", color: ready ? Ink.good : Ink.faint, fill: ready ? Ink.goodBg : Ink.hover) }
                        Text(statusText).font(inter(12)).foregroundStyle(Ink.faint)
                    }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { voiceInfo; Spacer(minLength: 8); routeControls }
                    VStack(alignment: .leading, spacing: 10) { voiceInfo; routeControls.padding(.leading, 36) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Life Coach").padding(.leading, -6)
            Card {
                let lp = s.lifePlanner
                let sub = lp.lastError.isEmpty ? (lp.lastRunAt > 0 ? "Last plan \(IdeStore.ago(s.now, lp.lastRunAt))" : "Apple Calendar & Reminders") : lp.lastError
                let info = HStack(spacing: 12) {
                    Image(systemName: "calendar.badge.clock").font(.system(size: 15)).foregroundStyle(lp.mode == "off" ? Ink.muted : Ink.honey).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Apple Calendar & Reminders").font(inter(14, .medium))
                        Text(sub).font(inter(12)).foregroundStyle(lp.lastError.isEmpty ? Ink.faint : Ink.alert).lineLimit(2)
                    }
                }
                let ctls = HStack(spacing: 6) {
                    filterPill("Off", active: lp.mode == "off") { s.setLifePlannerMode("off") }
                    filterPill("Propose", active: lp.mode == "propose") { s.setLifePlannerMode("propose") }
                    filterPill("Auto-sync", active: lp.mode == "auto") { s.setLifePlannerMode("auto") }
                    Button("Open Coach ›") { s.lifeViewTab = "plan"; s.searchResult = "coach"; s.lifeViewRev += 1; s.show(.knowledge) }.buttonStyle(Pill())
                    if !lp.appliedItems.isEmpty { Button("Undo") { s.undoLifePlan() }.buttonStyle(Pill()) }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { info; Spacer(minLength: 8); ctls }
                    VStack(alignment: .leading, spacing: 10) { info; ctls.padding(.leading, 36) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Permissions & Developer Mode").padding(.leading, -6)
            Card {
                devRow("wrench.and.screwdriver", "Developer / Full-Autonomy Mode", s.developerMode ? "On · ⌃⌥⎋ always reclaims control" : "Off · asks before taking over mouse/keyboard") {
                    Button(s.developerMode ? "Turn Off" : "Enable") { s.setDeveloperMode(!s.developerMode) }.buttonStyle(Pill())
                }
                Hair()
                let missing: [(String, String)] = [(!s.tccAx ? ("Accessibility", "Privacy_Accessibility") : nil), (!s.tccScreen ? ("Screen Recording", "Privacy_ScreenCapture") : nil), (!s.tccFda ? ("Full Disk Access", "Privacy_AllFiles") : nil)].compactMap { $0 }
                devRow("checkmark.shield", "Mac Permissions", missing.isEmpty ? "Accessibility, Screen Recording & Full Disk Access granted" : "Missing: \(missing.map(\.0).joined(separator: ", "))") {
                    if let first = missing.first {
                        Tag(text: "\(3 - missing.count)/3", color: Ink.honey, fill: Ink.hover)
                        Button("Enable \(first.0)") { s.openPrivacyPane(first.1) }.buttonStyle(Pill(primary: true))
                    } else {
                        Tag(text: "All granted", color: Ink.good, fill: Ink.goodBg)
                    }
                }
            }
            SectionLabel(text: "Browser extension").padding(.leading, -6)
            Card {
                let safariConnected = s.nodes.contains { n in n.kind == "browser" && n.seen > s.now - 90_000 && (n.engine == "safari" || (n.engine.isEmpty && n.name.localizedCaseInsensitiveContains("safari"))) }
                devRow("safari", "Safari", safariConnected ? "Connected" : "Bundled in Hive — turn on once in Safari Settings.") {
                    if safariConnected { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                    else { Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill()) }
                }
                Hair()
                devRow("globe", "Chrome, Edge, or Brave", "Load unpacked from bundled extension folder.") { Button("Set Up Chrome Extension") { s.getChromeExtension() }.buttonStyle(Pill()) }
            }
            SectionLabel(text: "Hive Server").padding(.leading, -6)
            Card {
                devRow("server.rack", "Automatic server updates", "Updates automatically when idle") { Tag(text: "Auto", color: Ink.good, fill: Ink.goodBg) }
                if !s.buildChanges.isEmpty {
                    Hair()
                    VStack(alignment: .leading, spacing: 6) {
                        Button { showChanges.toggle() } label: {
                            HStack(spacing: 6) {
                                Text("\(s.buildNote) · \(s.buildChanges.count)").font(inter(12, .semibold)).foregroundStyle(Ink.muted)
                                Image(systemName: showChanges ? "chevron.up" : "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(Ink.faint)
                                Spacer()
                            }.contentShape(Rectangle())
                        }.buttonStyle(HandPlain())
                        if showChanges {
                            ForEach(Array(s.buildChanges.enumerated()), id: \.offset) { _, c in
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text("•").foregroundStyle(Ink.honey)
                                    Text(c).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                                }
                            }
                        }
                    }.padding(.horizontal, 14).padding(.vertical, 10)
                }
            }
            if !s.harnesses.isEmpty {
                HStack(alignment: .firstTextBaseline) {
                    SectionLabel(text: "Connected coding harnesses").padding(.leading, -6)
                    Spacer()
                    Button { s.scanHarnesses(connect: "all") } label: {
                        HStack(spacing: 6) {
                            if s.connectingHarnesses { Spinner() }
                            Text(s.connectingHarnesses ? "Connecting…" : "Connect all")
                        }
                    }.buttonStyle(Pill()).disabled(s.connectingHarnesses)
                }
                if !s.connectingHarnesses && !s.connectResult.isEmpty {
                    Text(s.connectResult).font(inter(12.5, .medium)).foregroundStyle(s.connectFailed ? Ink.alert : Ink.good)
                        .multilineTextAlignment(.trailing).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .trailing).padding(.top, 4).padding(.bottom, 8)
                }
                Card {
                    ForEach(Array(s.harnesses.enumerated()), id: \.element.id) { i, h in
                        if i > 0 { Hair() }
                        HStack(spacing: 8) {
                            Text(h.name).font(inter(14, .medium)).foregroundStyle(h.installed ? Ink.text : Ink.faint).lineLimit(1)
                            Spacer()
                            if !h.installed { Text("Not installed").font(inter(12.5)).foregroundStyle(Ink.faint) }
                            if h.mcp { Tag(text: "MCP", color: Ink.good, fill: Ink.goodBg) }
                            if h.hooks { Tag(text: "Hooks", color: Ink.good, fill: Ink.goodBg) }
                            if h.installed && !h.mcp { Button("Connect") { s.scanHarnesses(connect: h.id) }.buttonStyle(Pill()).disabled(s.connectingHarnesses) }
                        }.padding(.horizontal, 14).frame(height: 48)
                    }
                }
            }
            if !s.nodes.isEmpty {
                SectionLabel(text: "Connected devices").padding(.leading, -6)
                Card {
                    ForEach(Array(s.nodes.enumerated()), id: \.element.id) { i, n in
                        if i > 0 { Hair() }
                        HStack(spacing: 12) {
                            Image(systemName: icon(n.kind)).font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                            Text(n.name.isEmpty ? n.kind : n.name).font(inter(14, .medium)).lineLimit(1)
                            Spacer()
                            if s.now - n.seen < 90_000 { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) } else { Text(IdeStore.ago(s.now, n.seen)).font(inter(12.5)).foregroundStyle(Ink.faint) }
                        }.padding(.horizontal, 14).frame(height: 48)
                    }
                }
            }
        }.onAppear { s.scanHarnesses(); s.loadChangelog(); s.refreshProviders(); Task { voice = await s.loadVoiceSettings() } }
    }
}

struct AccountsCard: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        Card {
            ForEach(Array(s.providers.enumerated()), id: \.element.id) { i, p in
                if i > 0 { Hair() }
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(p.label).font(inter(14, .medium))
                            Text(p.detail).font(inter(12)).foregroundStyle(Ink.faint)
                        }
                        Spacer()
                        if p.signedIn {
                            if p.isDefault { Tag(text: "Default", color: Ink.honey, fill: Ink.honeyBg) }
                            else { Button("Set default") { s.setDefaultProvider(p.id) }.buttonStyle(Pill()); Tag(text: "Signed in", color: Ink.good, fill: Ink.goodBg) }
                        } else if p.installed && p.detail != "Checking…" { Button(p.pending ? "Retry" : "Sign in") { s.loginProvider(p.id) }.buttonStyle(Pill()) }
                    }
                    if p.pending {
                        HStack(spacing: 10) {
                            if let u = URL(string: p.loginUrl), !p.loginUrl.isEmpty { Button("Open sign-in page") { NSWorkspace.shared.open(u) }.buttonStyle(Pill()) }
                            if !p.loginCode.isEmpty { Text("Code: \(p.loginCode)").font(mono(13)).foregroundStyle(Ink.honey).textSelection(.enabled) }
                        }
                        if p.needsCode { HStack(spacing: 8) { Field(prompt: "Paste sign-in code or callback URL…", text: Binding(get: { s.authCodes[p.id] ?? "" }, set: { s.authCodes[p.id] = $0 })) { s.submitAccountCode(p.id) }; Button("Submit") { s.submitAccountCode(p.id) }.buttonStyle(Pill(primary: true)) } }
                    }
                    if !p.loginError.isEmpty { Text(p.loginError).font(inter(12)).foregroundStyle(Ink.alert) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
        }
    }
}
