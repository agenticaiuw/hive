import AppKit
import Foundation
import SwiftUI
// MARK: - Pages
private struct RuleUsageSheet: View {
    @ObservedObject var s: IdeStore
    let rule: RuleItem; let close: () -> Void
    var body: some View {
        let key = "rule:\(rule.id)", loading = s.usageLoading.contains(key), events = s.usageCache[key] ?? []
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
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(events.prefix(40)) { ev in
                            HStack(alignment: .top, spacing: 8) {
                                let ok = ev.kind == "ack" || ev.kind == "check" || ev.kind == "influence", bad = ev.kind == "fail"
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
                                if ev.taskId > 0 { Button("Open ›") { close(); s.open(task: ev.taskId) }.buttonStyle(Pill()).fixedSize() }
                            }.padding(9).background(Ink.card, in: RoundedRectangle(cornerRadius: 9)).overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Ink.line))
                        }
                    }
                }
            }
            Spacer(minLength: 0)
        }.padding(18).frame(width: 560, height: 480, alignment: .topLeading).background(Ink.bg)
    }
}

private struct DelegatedActionSheet: View {
    @ObservedObject var s: IdeStore
    @State var target = "X"
    @State var when = ""
    @State var draft: String
    let close: () -> Void
    private let targets = ["X", "LinkedIn", "Instagram", "Email", "Custom"]
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack { Text("Schedule / Post via Cloud VM").font(inter(15, .semibold)); Spacer(); Button("Close", action: close).buttonStyle(Pill()) }
            Text("Runs write-only on your Cloud VM so local site blockers stay locked.").font(inter(12)).foregroundStyle(Ink.faint)
            HStack(spacing: 6) {
                ForEach(targets, id: \.self) { t in
                    Button(t) { target = t }.buttonStyle(Pill(primary: target == t))
                }
            }
            Field(prompt: "When (blank = now, or e.g. +2h, tomorrow 9am, 2026-12-17T14:00)", text: $when) {}
            TextEditor(text: $draft).font(inter(13.5)).foregroundStyle(Ink.text).scrollContentBackground(.hidden)
                .padding(8).frame(height: 120).background(Ink.card, in: RoundedRectangle(cornerRadius: 9)).overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Ink.line))
            HStack {
                Spacer()
                Button("Queue on Cloud VM") { s.scheduleDelegatedAction(target: target, when: when, draft: draft); close() }
                    .buttonStyle(Pill(primary: true)).disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }.padding(18).frame(width: 500).background(Ink.bg)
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
    @State private var tab = 0
    @State private var selectedScope: String? = nil
    @State private var query = ""
    @State private var expandedRefs: Set<Int> = []
    @State private var sortBy = "default"
    @State private var showComposer = false
    @State private var inspectedRule: RuleItem? = nil
    private static let sortModes: [(id: String, label: String)] = [
        ("default", "Default"), ("shown", "Most shown"), ("acked", "Most acked"),
        ("noise", "0-ack noise"), ("unused", "Unused"), ("failed", "Failed"), ("newest", "Newest")
    ]
    private var sortLabel: String { Self.sortModes.first { $0.id == sortBy }?.label ?? "Default" }

    init(s: IdeStore) {
        self.s = s; _query = State(initialValue: s.searchResult)
        _tab = State(initialValue: s.rules.contains { "r\($0.id)" == s.searchResult && $0.isExtension } ? 1 : 0)
    }
    private var agentRules: [RuleItem] { s.rules.filter { !$0.isExtension } }
    private var siteTweaks: [RuleItem] { s.rules.filter { $0.isExtension } }
    private var activeRules: [RuleItem] { tab == 0 ? agentRules : siteTweaks }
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

    private func tabBtn(_ title: String, _ count: Int, _ idx: Int) -> some View {
        Button { tab = idx; selectedScope = nil; confirm = nil; if idx != 0 { showComposer = false } } label: {
            HStack(spacing: 5) {
                Text(title).font(inter(12.5, tab == idx ? .semibold : .medium)).foregroundStyle(tab == idx ? Ink.honey : Ink.muted)
                if count > 0 { Text("\(count)").font(inter(11.5)).foregroundStyle(Ink.faint) }
            }
            .padding(.horizontal, 10).frame(height: 26)
            .background(tab == idx ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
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

    @ViewBuilder private func ruleMetaLeft(_ r: RuleItem, _ trigs: [String], _ refsOpen: Bool) -> some View {
        ForEach(trigs, id: \.self) { t in
            let isCheck = t == "check script", help = isCheck ? r.checkCmd : (t == "always" ? "Applies on every prompt in scope" : r.whenJson)
            let tag = Tag(text: t, color: isCheck ? Ink.good : Ink.muted, fill: isCheck ? Ink.goodBg : Ink.hover).truncationMode(.middle).help(help)
            if t.hasPrefix("path: ") || t.hasPrefix("kw: ") { tag } else { tag.fixedSize() }
        }
        if !r.codeRefs.isEmpty {
            Button { if refsOpen { expandedRefs.remove(r.id) } else { expandedRefs.insert(r.id) } } label: {
                HStack(spacing: 4) { Text("\(r.codeRefs.count) file\(r.codeRefs.count == 1 ? "" : "s")"); Image(systemName: refsOpen ? "chevron.up" : "chevron.down").font(.system(size: 8.5, weight: .semibold)) }
                    .font(inter(11.5, .semibold)).foregroundStyle(refsOpen ? Ink.text : Ink.muted).padding(.horizontal, 8).padding(.vertical, 3)
                    .background(refsOpen ? Ink.on : Ink.hover, in: Capsule()).contentShape(Capsule())
            }.buttonStyle(HandPlain()).fixedSize().help(refsOpen ? "Hide linked files" : "Show linked files")
        }
    }

    @ViewBuilder private func ruleMetaRight(_ r: RuleItem, _ hasCheck: Bool) -> some View {
        let exp = max(r.exposures, r.hits)
        if r.noisy {
            Tag(text: r.overrides > 0 ? "noisy · \(r.overrides) override\(r.overrides == 1 ? "" : "s")" : "noisy", color: Ink.honey, fill: Ink.honeyBg)
                .fixedSize().help("Flagged as not useful \(r.overrides) time\(r.overrides == 1 ? "" : "s")")
        }
        if r.isGuardrail {
            Tag(text: "guardrail", color: Ink.muted, fill: Ink.hover).fixedSize()
                .help("Negative guardrail — protected from zero-ack pruning due to Silent-Compliance Bias")
        }
        let usageOpen = inspectedRule?.id == r.id
        if r.acks > 0 || exp > 0 {
            let lbl = r.acks > 0 ? "\(r.acks) ack\(r.acks == 1 ? "" : "s") · \(exp) shown" : "0 acks · \(exp) shown"
            let fg = r.acks > 0 ? Ink.muted : (r.unusedNoise ? Ink.honey : Ink.faint), bg = usageOpen ? Ink.on : (r.acks == 0 && r.unusedNoise ? Ink.honeyBg : Ink.hover)
            Button { inspectedRule = r; s.loadUsage(kind: "rule", id: r.id) } label: {
                Tag(text: lbl + " ›", color: usageOpen ? Ink.text : fg, fill: bg).fixedSize()
            }.buttonStyle(HandPlain()).help("Inspect sessions where this rule was shown or acknowledged")
        } else if !r.isExtension && !hasCheck && r.fails == 0 {
            Button { inspectedRule = r; s.loadUsage(kind: "rule", id: r.id) } label: {
                Text("unused").font(inter(11, .medium)).foregroundStyle(Ink.faint).padding(.horizontal, 7).padding(.vertical, 2)
                    .overlay(Capsule().strokeBorder(Ink.line)).fixedSize()
            }.buttonStyle(HandPlain()).help("No recorded rule exposures or acknowledgments yet")
        }
        if r.fails > 0 {
            Tag(text: "\(r.fails) fail\(r.fails == 1 ? "" : "s")", color: Ink.alert, fill: Ink.alertBg).fixedSize().help("Failed \(r.fails) time\(r.fails == 1 ? "" : "s")")
        }
    }

    private func ruleCard(_ r: RuleItem) -> some View {
        let trigs = r.triggers, hasCheck = !r.checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let refs = r.codeRefs, refsOpen = expandedRefs.contains(r.id), hasLeft = !trigs.isEmpty || !refs.isEmpty
        let hasRight = r.noisy || r.isGuardrail || r.acks > 0 || max(r.exposures, r.hits) > 0 || r.fails > 0 || (!r.isExtension && !hasCheck)
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("R\(r.id)").font(mono(11)).foregroundStyle(Ink.faint).fixedSize()
                Text(IdeStore.scopeName(r.scope)).font(mono(11)).foregroundStyle(Ink.muted).lineLimit(1).truncationMode(.middle)
                    .padding(.horizontal, 7).padding(.vertical, 2).background(Ink.hover, in: Capsule())
                Spacer(minLength: 4)
                RuleNotUsefulButton { s.overrideRule(r.id) }.fixedSize()
                DeleteButton(armed: confirm == r.id) { if confirm == r.id { s.deleteRule(r.id); confirm = nil } else { confirm = r.id } }.fixedSize()
            }
            Text(r.text).font(inter(13.5)).foregroundStyle(Ink.text).lineSpacing(3).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            Spacer(minLength: 0)
            if hasLeft || hasRight {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 5) { ruleMetaLeft(r, trigs, refsOpen); Spacer(minLength: 4); ruleMetaRight(r, hasCheck) }
                    VStack(alignment: .leading, spacing: 5) {
                        if hasLeft { HStack(spacing: 5) { ruleMetaLeft(r, trigs, refsOpen) } }
                        if hasRight { HStack(spacing: 5) { ruleMetaRight(r, hasCheck) } }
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
                HStack(spacing: 2) { tabBtn("Rules", agentRules.count, 0); tabBtn("Meta", siteTweaks.count, 1) }
                    .padding(3).background(Ink.card, in: RoundedRectangle(cornerRadius: 8))
                Spacer(minLength: 8)
                FilterField(prompt: "Filter…", text: $query).frame(width: 190)
                Menu {
                    Picker("Sort", selection: $sortBy) { ForEach(Self.sortModes, id: \.id) { Text($0.label).tag($0.id) } }.pickerStyle(.inline)
                } label: {
                    HStack(spacing: 4) { Text("Sort: \(sortLabel)").font(inter(12, .medium)); Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)) }
                        .foregroundStyle(sortBy == "default" ? Ink.muted : Ink.honey).padding(.horizontal, 9).frame(height: 28)
                        .background(Ink.card, in: RoundedRectangle(cornerRadius: 7)).overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(Ink.line))
                }.menuStyle(.button).buttonStyle(HandPlain()).menuIndicator(.hidden).fixedSize().handCursor()
                if tab == 0 {
                    Button(showComposer ? "Cancel" : "+ New") { showComposer.toggle() }.buttonStyle(Pill(primary: !showComposer))
                }
            }.padding(.bottom, showComposer ? 10 : 4)
            if tab == 0 && showComposer {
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
            if tab == 0 && !s.autoAllows.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    SectionLabel(text: "Auto-approved permissions", count: s.autoAllows.count).padding(.leading, -6)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(s.autoAllows) { item in
                                HStack(spacing: 6) {
                                    Text(Self.allowLabel(item.title)).font(inter(12, .medium)).foregroundStyle(Ink.text)
                                    if !item.scope.isEmpty { Text(item.scope).font(mono(10.5)).foregroundStyle(Ink.faint) }
                                    Button("Ask again ×") { s.revokeAutoAllow(item.id) }
                                        .buttonStyle(HandPlain()).font(inter(11, .medium)).foregroundStyle(Ink.honey)
                                        .padding(.horizontal, 6).padding(.vertical, 2).background(Ink.honeyBg, in: Capsule())
                                }
                                .padding(.horizontal, 10).padding(.vertical, 6)
                                .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                            }
                        }
                    }
                }.padding(.bottom, 10)
            }
            if groups.isEmpty {
                Text(!query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "No matching rules." : (tab == 0 ? "No agent rules yet." : "No browser Meta-extensions yet."))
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

// Notes: plain Apple Notes-style two-pane workspace (single font/size, Return=newline, auto-save, zero formatting).
struct HomeView: View {
    @ObservedObject var s: IdeStore
    @State private var filter = ""
    @State private var armedDelete: Int? = nil
    @State private var showSchedule = false
    private var topOpportunity: ObjectItem? { s.objects.first { $0.kind == "opportunity" && $0.status == "open" } }

    private var activeNote: ObjectItem? { s.selectedNoteId.flatMap { id in s.notes.first { $0.id == id } } }
    private var visibleNotes: [ObjectItem] {
        let q = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        return s.notes.filter { ($0.status != "done" || $0.id == s.selectedNoteId) && (q.isEmpty || $0.text.localizedCaseInsensitiveContains(q) || $0.title.localizedCaseInsensitiveContains(q)) }
    }
    private func firstLine(_ text: String, fallback: String) -> String {
        let line = text.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        return line.isEmpty ? fallback : line
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    HStack(spacing: 5) {
                        Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Ink.faint)
                        TextField("Search", text: $filter).textFieldStyle(.plain).font(inter(12.5))
                        if !filter.isEmpty { Button { filter = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()) }
                    }.padding(.horizontal, 8).frame(height: 28).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                    Button { s.newNote() } label: {
                        Image(systemName: "square.and.pencil").font(.system(size: 13)).foregroundStyle(Ink.text)
                            .frame(width: 28, height: 28).background(Ink.card, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                    }.buttonStyle(HandPlain()).keyboardShortcut("n", modifiers: .command).help("New note (⌘N)")
                }.padding(10)
                Hair()
                ScrollView {
                    LazyVStack(spacing: 2) {
                        if s.selectedNoteId == nil {
                            Text(firstLine(s.idea, fallback: "New Note")).font(inter(13)).foregroundStyle(Ink.text).lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 10).padding(.vertical, 8).background(Ink.on, in: RoundedRectangle(cornerRadius: 8))
                        }
                        ForEach(visibleNotes) { n in
                            let on = s.selectedNoteId == n.id
                            HStack(spacing: 6) {
                                Button { s.openNoteEditor(n.id) } label: {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(firstLine(n.text, fallback: "Untitled")).font(inter(13)).foregroundStyle(Ink.text).lineLimit(1)
                                        Text(IdeStore.ago(s.now, n.updated) + (n.status == "handed" ? " · Handed" : "")).font(inter(11)).foregroundStyle(n.status == "handed" ? Ink.honey : Ink.faint)
                                    }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                                }.buttonStyle(HandPlain())
                                if on || armedDelete == n.id {
                                    DeleteButton(armed: armedDelete == n.id) {
                                        if armedDelete == n.id { armedDelete = nil; s.deleteNoteEditor(n.id) }
                                        else { armedDelete = n.id; Task { try? await Task.sleep(for: .seconds(3)); if armedDelete == n.id { armedDelete = nil } } }
                                    }.help("Delete note")
                                }
                            }.padding(.horizontal, 10).padding(.vertical, 7).background(on ? Ink.on : Color.clear, in: RoundedRectangle(cornerRadius: 8))
                        }
                    }.padding(6)
                }.scrollIndicators(.never)
            }.frame(width: 220).background(Ink.side)
            Rectangle().fill(Ink.line).frame(width: 1)
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    VoiceMic(target: .idea)
                    Spacer()
                    if !s.calendarConnected {
                        Button { s.connectAppleCalendar() } label: {
                            HStack(spacing: 4) {
                                Image(systemName: "calendar").font(.system(size: 10.5))
                                Text("Connect Calendar").font(inter(11.5, .medium))
                            }
                            .foregroundStyle(Ink.muted).padding(.horizontal, 9).frame(height: 24)
                            .background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line))
                            .contentShape(Capsule())
                        }.buttonStyle(HandPlain()).help("Grant Calendar & Reminders access for Reflect nudges")
                    }
                    if !s.notes.isEmpty {
                        Button { s.planWeekFromNotes() } label: { Text("Plan Week").font(inter(12)).foregroundStyle(Ink.muted) }.buttonStyle(HandPlain()).help("Turn open notes and goals into Apple Calendar blocks and Reminders")
                        Button { s.reflectOnNotes() } label: {
                            HStack(spacing: 5) {
                                if s.reflecting { Spinner() }
                                Text(s.reflecting ? "Reflecting…" : "Reflect").font(inter(12))
                            }.foregroundStyle(s.reflecting ? Ink.honey : Ink.muted)
                        }.buttonStyle(HandPlain()).disabled(s.reflecting).help("Review your notes, calendar & sleep rhythm to suggest 1-tap next actions")
                    }
                    Button { showSchedule = true } label: { Text("Schedule / Post").font(inter(12)).foregroundStyle(Ink.muted) }.buttonStyle(HandPlain()).help("Queue a write-only post or action on Cloud VM")
                    if let n = activeNote, n.status == "handed" {
                        Button { s.openNote(n) } label: { Text(n.taskId > 0 ? "Agent #\(n.taskId) ›" : "Handed ›").font(inter(12)).foregroundStyle(Ink.link) }.buttonStyle(HandPlain())
                    } else if !s.idea.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Button("→ Hand to Agent") { s.handActiveNote() }.buttonStyle(Pill())
                    }
                }.padding(.horizontal, 16).frame(height: 38)
                Hair()
                if s.reflecting || !s.reflectNote.isEmpty {
                    HStack(spacing: 8) {
                        if s.reflecting { Spinner() }
                        Text(s.reflectNote.isEmpty ? "Reviewing your notes, calendar & sleep rhythm…" : s.reflectNote).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2)
                        Spacer(minLength: 6)
                        if !s.reflecting, s.reflectUndo != nil { Button("Undo") { s.undoLastReflectAction() }.buttonStyle(Pill()) }
                        if !s.reflecting { Button { s.reflectNote = ""; s.reflectUndo = nil } label: { Image(systemName: "xmark").font(.system(size: 10)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()) }
                    }.padding(.horizontal, 16).padding(.vertical, 7).background(Ink.side)
                    Hair()
                }
                if let nudge = s.nudges.first {
                    let busy = s.busyNudgeIds.contains(nudge.id)
                    let sub = [nudge.actionSummary, nudge.why].filter { !$0.isEmpty }.joined(separator: " · ")
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(nudge.title).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                                if s.nudges.count > 1 { Text("1/\(s.nudges.count)").font(inter(11)).foregroundStyle(Ink.faint) }
                            }
                            if !sub.isEmpty { Text(sub).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(2) }
                        }
                        Spacer(minLength: 6)
                        Button(busy ? "Working…" : (nudge.actionLabel.isEmpty ? "Apply" : nudge.actionLabel)) { s.actOnNudge(nudge, dismiss: false) }.buttonStyle(Pill(primary: true)).disabled(busy)
                        Button("Skip") { s.actOnNudge(nudge, dismiss: true) }.buttonStyle(HandPlain()).font(inter(12)).foregroundStyle(Ink.faint).disabled(busy)
                    }
                    .padding(.horizontal, 16).padding(.vertical, 8).background(Ink.side)
                    Hair()
                } else if let opp = topOpportunity {
                    let sub = (opp.dataDict["why_now"] as? String) ?? (opp.dataDict["rationale"] as? String) ?? ""
                    HStack(spacing: 10) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(opp.title).font(inter(12.5, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                            if !sub.isEmpty { Text(sub).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(2) }
                        }
                        Spacer(minLength: 6)
                        Button("Apply / Schedule") { s.actOnOpportunity(opp, mode: "execute") }.buttonStyle(Pill(primary: true))
                        Button("Skip") { s.actOnOpportunity(opp, mode: "dismiss") }.buttonStyle(HandPlain()).font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    .padding(.horizontal, 16).padding(.vertical, 8).background(Ink.side)
                    Hair()
                }
                VoiceStatus(target: .idea).padding(.horizontal, 24)
                TextEditor(text: $s.idea)
                    .font(inter(15)).foregroundStyle(Ink.text).scrollContentBackground(.hidden)
                    .padding(.horizontal, 24).padding(.vertical, 18)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    .onChange(of: s.idea) { _, next in s.scheduleNoteSave(next) }
            }.background(Ink.bg)
        }
        .onAppear {
            s.refreshCalendarStatus()
            if s.selectedNoteId == nil && s.idea.isEmpty, let first = s.notes.first(where: { $0.status != "done" }) { s.openNoteEditor(first.id) }
        }
        .onChange(of: s.notes.count) { _, _ in
            if s.selectedNoteId == nil && s.idea.isEmpty, let first = s.notes.first(where: { $0.status != "done" }) { s.openNoteEditor(first.id) }
        }
        .sheet(isPresented: $showSchedule) { DelegatedActionSheet(s: s, draft: s.idea) { showSchedule = false } }
    }
}

// Agents: + New Agent, who needs you (why and what it needs), who is working, and finished work folded into one Digest line.
struct AgentsPage: View {
    @ObservedObject var s: IdeStore
    @State private var digest = false
    @State private var showSchedule = false
    var body: some View {
        let sessions = s.sessions, needs = sessions.filter { $0.focus.status == "needs" }, working = sessions.filter { $0.focus.status == "working" }
        let allDone = sessions.filter { $0.focus.status == "done" }
        let readyToReview = allDone.filter { !s.isDoneReviewed($0.focus) }, archivedDone = allDone.filter { s.isDoneReviewed($0.focus) }
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Button("+ New Agent") { s.newAgent() }.buttonStyle(Pill()).help("Start a new agent")
                    Button("Schedule / Post") { showSchedule = true }.buttonStyle(Pill()).help("Queue a write-only post or action on Cloud VM")
                }.padding(.horizontal, 4)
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
                                        let meta = [a.lastRunAt > 0 ? "Last pass \(IdeStore.ago(s.now, a.lastRunAt))" : "Watching live", a.pendingEvents > 0 ? "\(a.pendingEvents) queued" : "", a.openGaps > 0 ? "\(a.openGaps) open gaps" : "", a.summary].filter { !$0.isEmpty }.joined(separator: " · ")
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
                    Text("No active agents").font(inter(14)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.top, 14)
                }
                digestFooter(paused: sessions.filter { IdeStore.pending.contains($0.focus.status) }, done: archivedDone)
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 30).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
        .sheet(isPresented: $showSchedule) { DelegatedActionSheet(s: s, draft: "") { showSchedule = false } }
    }

    @ViewBuilder private func digestFooter(paused: [BoardSession], done: [BoardSession]) -> some View {
        let parts = [paused.isEmpty ? nil : "\(paused.count) paused", done.isEmpty ? nil : "\(done.count) finished"].compactMap { $0 }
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
                    if !paused.isEmpty { SectionLabel(text: "Paused"); ForEach(paused) { digestRow($0.focus, paused: true) } }
                    if !done.isEmpty { SectionLabel(text: "Finished"); ForEach(done) { digestRow($0.focus, paused: false) } }
                }
            }.padding(.top, 28)
        }
    }

    private func digestRow(_ t: TaskItem, paused: Bool) -> some View {
        let preview = [t.outcome, paused ? t.need : "", paused ? t.progress : ""].first { !$0.isEmpty } ?? ""
        return HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 8) {
                        Text(t.displayTitle).font(inter(13, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                        Spacer(minLength: 6)
                        Tag(text: t.harness).fixedSize()
                        if !t.device.isEmpty { Tag(text: t.device).fixedSize() }
                        if !t.project.isEmpty && t.project.caseInsensitiveCompare(t.displayTitle) != .orderedSame { Tag(text: t.project).fixedSize() }
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                    }
                    if !preview.isEmpty { Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
                }.padding(.vertical, 6).frame(minHeight: 36).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(preview.isEmpty ? t.displayTitle : preview)
            if paused { Button("Done") { s.settleTask(t.id) }.buttonStyle(Pill()).help("Close task #\(t.id)") }
        }.padding(.horizontal, 10)
    }

    private func reviewRow(_ t: TaskItem) -> some View {
        let preview = [t.outcome, t.progress, t.quote].first { !$0.isEmpty } ?? ""
        return HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) { Circle().fill(Ink.good).frame(width: 7, height: 7); Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1); Spacer(minLength: 4); Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint) }
                    if !preview.isEmpty { Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2) }
                    HStack(spacing: 6) { Tag(text: "Done", color: Ink.good, fill: Ink.goodBg).fixedSize(); Tag(text: t.harness).fixedSize(); if !t.project.isEmpty && t.project.caseInsensitiveCompare(t.displayTitle) != .orderedSame { Tag(text: t.project) } }
                }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(preview.isEmpty ? t.displayTitle : preview)
            Button { s.markReviewed(t) } label: { Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.muted).frame(width: 26, height: 26).background(Ink.hover, in: Circle()) }.buttonStyle(HandPlain()).help("Mark reviewed")
        }.padding(.horizontal, 12).padding(.vertical, 10).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.good.opacity(0.32)))
    }

    // One live agent: harness, project and a single line of what it is doing; one that needs you says both why and what it needs.
    private func agentRow(_ t: TaskItem) -> some View {
        let warn = t.status == "needs"
        let sub = t.title != t.displayTitle ? t.title : ""
        let line = [sub, t.progress, t.lastLog, t.quote].first { !$0.isEmpty } ?? ""
        let showNeed = !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24)))
            let errCard = warn && t.effectiveNeedsIsError
            return Button { s.open(task: t.id) } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    if t.status == "working" { Spinner() }
                    Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint)
                }
                if warn {
                    if !t.why.isEmpty { Text(t.why).font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(2) }
                    if showNeed { Text(t.need).font(inter(12.5)).foregroundStyle(Ink.honey).lineLimit(2) }
                    if t.why.isEmpty && t.need.isEmpty { Text("Needs your confirmation").font(inter(12.5)).foregroundStyle(Ink.honey) }
                } else if !line.isEmpty {
                    Text(line).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                }
                HStack(spacing: 6) {
                    Tag(text: t.harness).fixedSize()
                    if !t.device.isEmpty { Tag(text: t.device, color: Ink.text, fill: Ink.hover).fixedSize() }
                    if !t.project.isEmpty && t.project.caseInsensitiveCompare(t.displayTitle) != .orderedSame { Tag(text: t.project) }
                }
            }
            .multilineTextAlignment(.leading).padding(.horizontal, 12).padding(.vertical, 10).frame(maxWidth: .infinity, alignment: .leading)
            .background(errCard ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(errCard ? Ink.alertLine : warn ? Ink.honey.opacity(0.42) : Ink.line)).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).help(t.title)
    }
}
struct KnowledgePage: View {
    @ObservedObject var s: IdeStore
    @State private var category: String?
    init(s: IdeStore) { self.s = s; _category = State(initialValue: s.searchResult.isEmpty ? nil : s.searchResult) }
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
    var body: some View {
        PageColumn(maxWidth: 1080) {
            HStack(spacing: 8) {
                Button("Knowledge") { s.kbViewTab = "overview"; category = nil; s.lifeViewRev += 1 }.buttonStyle(Pill(primary: category == nil))
                Button("Life OS") { category = "life_os"; s.lifeViewRev += 1 }.buttonStyle(Pill(primary: category == "life_os")).help("Goal Graph, Knowledge Tree & Quizzes, and Action Queue")
                Button("Saved Logins · \(s.credentials.count)") { category = "vault" }.buttonStyle(Pill(primary: category == "vault"))
                Spacer()
                Button { showLearn.toggle() } label: {
                    HStack(spacing: 6) { Image(systemName: "sparkles").font(.system(size: 12, weight: .semibold)); Text("Index My Life") }
                }.buttonStyle(Pill(primary: true)).help("Index your recurring defaults, playbooks, and habits so agents can act from 1-sentence commands")
            }.padding(.bottom, 8)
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
                }.padding(.bottom, 8)
            }
            if category == "vault" {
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
                                Text(s.macPasswordSaved ? "Saved locally in macOS Keychain — agents can blind-type it for macOS prompts without seeing it." : "Save in macOS Keychain so agents can authenticate macOS prompts blindly.").font(inter(12)).foregroundStyle(Ink.muted)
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
            } else {
                ZStack {
                    TaskDashboard(id: category == "life_os" ? 0 : -1, version: s.lifeViewRev, loading: $lifeLoading).frame(minHeight: 680)
                    if lifeLoading { Spinner() }
                }.background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.line))
            }
        }
    }
}

// What is installed, then the community Marketplace to find more (agents look there too before building an interface from scratch).
struct AppsPage: View {
    @ObservedObject var s: IdeStore
    @State private var confirm: String? = nil
    @State private var query = ""
    private func note(_ text: String) -> some View { Text(text).font(inter(13.5)).foregroundStyle(Ink.faint).padding(.horizontal, 14).frame(height: 52) }
    private func row(_ a: AppItem, preview: Bool = false, @ViewBuilder actions: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 12) {
                if preview, let url = URL(string: a.previewUrl), !a.previewUrl.isEmpty {
                    AsyncImage(url: url) { img in img.resizable().aspectRatio(contentMode: .fill) } placeholder: { Color(Ink.hover) }
                        .frame(width: 176, height: 99).clipShape(RoundedRectangle(cornerRadius: 10))
                        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
                } else {
                    Image(systemName: a.kind == "interface" ? "slider.horizontal.3" : "square.grid.2x2").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24, height: 24)
                }
                VStack(alignment: .leading, spacing: 5) {
                    Text(a.name).font(inter(14, .medium)).lineLimit(1)
                    if !a.description.isEmpty { Text(a.description).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(3) }
                    if !a.tags.isEmpty { HStack(spacing: 5) { ForEach(a.tags, id: \.self) { Tag(text: $0) } } }
                    if preview && !a.howToUse.isEmpty {
                        VStack(alignment: .leading, spacing: 3) {
                            Text("How to use after installing").font(inter(11.5, .semibold)).foregroundStyle(Ink.faint).padding(.top, 3)
                            ForEach(Array(a.howToUse.enumerated()), id: \.offset) { idx, step in
                                Text("\(idx + 1). \(step)").font(inter(12)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
                Spacer(minLength: 8)
                actions()
            }
        }.padding(.horizontal, 14).padding(.vertical, 12)
    }
    var body: some View {
        PageColumn {
            HStack(alignment: .firstTextBaseline) {
                SectionLabel(text: "Installed").padding(.leading, -6)
                Spacer()
                Button("Import add-on…") { s.importApp() }.buttonStyle(Pill())
            }
            Card {
                if s.apps.isEmpty { note("Nothing installed yet. Ask Hive to build an app, or pick one from the Marketplace.") }
                ForEach(Array(s.apps.enumerated()), id: \.element.id) { i, a in
                    if i > 0 { Hair() }
                    row(a) {
                        Button("Open") { s.openApp(a.slug) }.buttonStyle(Pill(primary: true))
                        if a.tweakable { Button("Tweak with Agent") { s.tweakApp(a.slug) }.buttonStyle(Pill()) }
                        Button("Share / Export") { s.exportApp(a.slug) }.buttonStyle(Pill())
                        DeleteButton(armed: confirm == a.slug) { if confirm == a.slug { s.deleteApp(a.slug); confirm = nil } else { confirm = a.slug } }
                    }
                }
            }
            HStack(alignment: .firstTextBaseline) {
                SectionLabel(text: "Marketplace").padding(.leading, -6)
                Spacer()
                FilterField(prompt: "Search interfaces and add-ons…", text: $query)
            }.padding(.top, 14)
            Text("Interfaces and add-ons people have shared. Agents look here before building one from scratch.")
                .font(inter(12.5)).foregroundStyle(Ink.faint).padding(.bottom, 8)
            Card {
                let found = s.market ?? []
                if found.isEmpty { note(s.market == nil ? "Looking…" : "Nothing matches yet.") }
                ForEach(Array(found.enumerated()), id: \.element.id) { i, a in
                    if i > 0 { Hair() }
                    row(a, preview: true) {
                        if a.votes > 0 { Text("▲ \(a.votes)").font(inter(12)).foregroundStyle(Ink.faint) }
                        if s.apps.contains(where: { $0.slug == a.slug }) { Tag(text: "Installed") } else { Button("Install") { s.installAddon(a.slug) }.buttonStyle(Pill()) }
                    }
                }
            }
        }
        .task(id: query) {
            try? await Task.sleep(for: .milliseconds(query.isEmpty ? 0 : 250))
            if !Task.isCancelled { s.searchMarket(query) }
        }
    }
}

struct DevicesPage: View {
    @ObservedObject var s: IdeStore
    @State private var voice = IdeStore.shared.voiceSettings
    @State private var savingVoice = false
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
            SectionLabel(text: "Connect another device").padding(.leading, -6)
            Card {
                devRow("link", "Peer-to-peer pairing link", s.pairTicket.isEmpty ? "Starting P2P endpoint…" : s.pairTicket, monoDetail: true) {
                    Button("Copy link") { s.copyPairTicket() }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                    Button("New code") { s.loadPairTicket(rotate: true) }.buttonStyle(Pill())
                }
                Hair()
                if s.vmConnected {
                    devRow("cloud", "24/7 Cloud VM", "Agents run on your connected cloud server even when your laptop is asleep.") { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                } else {
                    devRow("cloud", "24/7 Cloud VM (Free on Oracle)", "Zero SSH or firewall setup — copies your link and auto-pairs over P2P. If Free ARM is full, use the auto-retry script in Oracle Cloud Shell.") {
                        Button("Deploy to Oracle") {
                            s.copyPairTicket()
                            if let u = URL(string: "https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip") { NSWorkspace.shared.open(u) }
                            s.flash("Pairing link copied — paste it in Oracle Resource Manager and click Create.")
                        }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                        Button("Copy retry script") {
                            NSPasteboard.general.clearContents(); NSPasteboard.general.setString("curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '\(s.pairTicket)'", forType: .string)
                            s.flash("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens.")
                        }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                    }
                }
            }.onAppear { if s.pairTicket.isEmpty { s.loadPairTicket(rotate: false) } }
            SectionLabel(text: "Voice & Dictation").padding(.leading, -6)
            Card {
                let localReady = VoiceEngine.shared.localReady, vmReady = voice.vmInstalled == true, ready = localReady || vmReady
                let statusText = localReady ? (vmReady ? "Local & Server ready" : "Local Parakeet ready") : (vmReady ? "Server Parakeet ready" : "Local model not installed")
                let routeControls = HStack(spacing: 6) {
                    Text("Run on:").font(inter(12)).foregroundStyle(Ink.faint)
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
                        Text("\(statusText) · Route: \(voice.runOn == "vm" ? "Server" : voice.runOn == "local" ? "Local" : "Auto")").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { voiceInfo; Spacer(minLength: 8); routeControls }
                    VStack(alignment: .leading, spacing: 10) { voiceInfo; routeControls.padding(.leading, 36) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Permissions & Developer Mode").padding(.leading, -6)
            Card {
                devRow("wrench.and.screwdriver", "Developer / Full-Autonomy Mode", s.developerMode ? "On: agents control apps & local tools without confirmation popups (⌃⌥⎋ always reclaims control)." : "Off by default. Optional power-user mode to skip takeover confirmation popups.") {
                    Tag(text: s.developerMode ? "On" : "Off", color: s.developerMode ? Ink.good : Ink.faint, fill: s.developerMode ? Ink.goodBg : Ink.hover)
                    Button(s.developerMode ? "Turn Off" : "Enable") { s.setDeveloperMode(!s.developerMode) }.buttonStyle(Pill(primary: !s.developerMode))
                }
                Hair()
                let missing: [(String, String)] = [(!s.tccAx ? ("Accessibility", "Privacy_Accessibility") : nil), (!s.tccScreen ? ("Screen Recording", "Privacy_ScreenCapture") : nil), (!s.tccFda ? ("Full Disk Access", "Privacy_AllFiles") : nil)].compactMap { $0 }
                devRow("checkmark.shield", "Mac Permissions", missing.isEmpty ? "Accessibility, Screen Recording, and Full Disk Access are all granted." : "Missing: \(missing.map(\.0).joined(separator: ", ")). macOS requires toggling each switch once in System Settings.") {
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
                devRow("safari", "Safari", safariConnected ? "Connected and ready for background agent browsing." : "Built into Hive — turn on once in Safari Settings; connects automatically.") {
                    if safariConnected { Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg) }
                    else { Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill(primary: true)) }
                }
                Hair()
                devRow("globe", "Chrome, Edge, or Brave", "Bundled inside Hive — click Set Up, then Load unpacked (connects automatically).") { Button("Set Up Chrome Extension") { s.getChromeExtension() }.buttonStyle(Pill()) }
            }
            SectionLabel(text: "Hive Server").padding(.leading, -6)
            Card {
                devRow("server.rack", "Automatic server updates", "Hive Server updates itself automatically when idle.") { Tag(text: "Auto", color: Ink.good, fill: Ink.goodBg) }
                if !s.buildChanges.isEmpty {
                    Hair()
                    VStack(alignment: .leading, spacing: 6) {
                        Text(s.buildNote).font(inter(12, .semibold)).foregroundStyle(Ink.faint)
                        ForEach(Array(s.buildChanges.enumerated()), id: \.offset) { _, c in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text("•").foregroundStyle(Ink.honey)
                                Text(c).font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled)
                            }
                        }
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                }
            }
            if !s.vmConnected {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: "powerplug").font(.system(size: 12.5, weight: .medium)).foregroundStyle(Ink.honey)
                    Text("Runs locally by default (Zero VM) — leave Hive on an old plugged-in laptop for 24/7 zero-block agents.").font(inter(13)).foregroundStyle(Ink.muted).lineSpacing(2)
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 11)
                .background(Ink.honeyBg.opacity(0.6), in: RoundedRectangle(cornerRadius: 14)).padding(.top, 10)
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
                    }.buttonStyle(Pill(primary: true)).disabled(s.connectingHarnesses)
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
        }.onAppear { s.scanHarnesses(); s.loadChangelog(); Task { voice = await s.loadVoiceSettings() } }
    }
}

// The AI accounts signed in on your Hive Server (VM), plus local tool sharing.
struct AccountsPage: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        PageColumn {
            SectionLabel(text: "On Hive Server").padding(.leading, -6)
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
                                else { Button("Set default") { s.setDefaultProvider(p.id) }.buttonStyle(Pill()) }
                                Tag(text: "Signed in", color: Ink.good, fill: Ink.goodBg)
                            } else if p.installed && p.detail != "Checking…" {
                                Button(p.pending ? "Retry" : "Sign in") { s.loginProvider(p.id) }.buttonStyle(Pill(primary: true))
                            }
                        }
                        if p.pending {
                            HStack(spacing: 10) {
                                if let u = URL(string: p.loginUrl), !p.loginUrl.isEmpty {
                                    Button("Open sign-in page") { NSWorkspace.shared.open(u) }.buttonStyle(Pill())
                                }
                                if !p.loginCode.isEmpty {
                                    Text("Code: \(p.loginCode)").font(mono(13)).foregroundStyle(Ink.honey).textSelection(.enabled)
                                }
                            }
                            if p.needsCode {
                                HStack(spacing: 8) {
                                    Field(prompt: "Paste sign-in code or callback URL…", text: Binding(get: { s.authCodes[p.id] ?? "" }, set: { s.authCodes[p.id] = $0 })) { s.submitAccountCode(p.id) }
                                    Button("Submit") { s.submitAccountCode(p.id) }.buttonStyle(Pill(primary: true))
                                }
                            }
                        }
                        if !p.loginError.isEmpty { Text(p.loginError).font(inter(12)).foregroundStyle(Ink.alert) }
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                }
            }
            Card {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("Automatically shares Hive’s rules & tasks with your local coding tools").font(inter(14)).fixedSize(horizontal: false, vertical: true)
                        if !s.connectingHarnesses && !s.connectResult.isEmpty {
                            Text(s.connectResult).font(inter(12.5, .medium)).foregroundStyle(s.connectFailed ? Ink.alert : Ink.good)
                                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        }
                    }
                    Spacer()
                    if synced && !s.connectingHarnesses { Tag(text: "Connected ✓", color: Ink.good, fill: Ink.goodBg) }
                    Button { s.scanHarnesses(connect: "all") } label: {
                        HStack(spacing: 6) {
                            if s.connectingHarnesses { Spinner() }
                            Text(s.connectingHarnesses ? "Connecting…" : synced ? "Re-sync" : "Connect")
                        }
                    }.buttonStyle(Pill()).disabled(s.connectingHarnesses)
                }.padding(.horizontal, 14).padding(.vertical, 11).frame(minHeight: 52)
            }.padding(.top, 12)
        }.onAppear { s.scanHarnesses() }   // Hive connects installed tools on startup; this shows whether they still are
    }
    // Every coding tool installed on this Mac already gets Hive's rules and tasks.
    private var synced: Bool { let local = s.harnesses.filter(\.installed); return !local.isEmpty && local.allSatisfy(\.mcp) }
}
