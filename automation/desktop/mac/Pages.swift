import AppKit
import Foundation
import SwiftUI
// MARK: - Pages
private struct UsageHistoryDrawer: View {
    @ObservedObject var s: IdeStore
    let kind: String; let id: Int
    var body: some View {
        let key = "\(kind):\(id)", loading = s.usageLoading.contains(key), events = s.usageCache[key] ?? []
        VStack(alignment: .leading, spacing: 6) {
            if loading && events.isEmpty { Text("Loading usage history…").font(inter(11.5)).foregroundStyle(Ink.faint) }
            else if events.isEmpty { Text("No detailed usage context recorded yet.").font(inter(11.5)).foregroundStyle(Ink.faint) }
            else {
                ForEach(events.prefix(12)) { ev in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        let ok = ev.kind == "ack" || ev.kind == "check", bad = ev.kind == "fail"
                        Tag(text: ev.kind, color: ok ? Ink.good : (bad ? Ink.alert : Ink.muted), fill: ok ? Ink.goodBg : (bad ? Ink.alertBg : Ink.hover)).fixedSize()
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 5) {
                                Text(ev.sessionTitle.isEmpty ? (ev.taskId > 0 ? "Session #\(ev.taskId)" : ev.trigger) : ev.sessionTitle).font(inter(12, .medium)).foregroundStyle(Ink.text).lineLimit(1)
                                if !ev.trigger.isEmpty { Text("· \(ev.trigger)").font(inter(11)).foregroundStyle(Ink.faint).lineLimit(1) }
                                if ev.at > 0 { Text("· \(IdeStore.ago(s.now, ev.at))").font(inter(11)).foregroundStyle(Ink.faint) }
                            }
                            if !ev.note.isEmpty { Text(ev.note).font(inter(11.5)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                        }
                        Spacer(minLength: 4)
                        if ev.taskId > 0 { Button("Open session ›") { s.open(task: ev.taskId) }.buttonStyle(Pill()).fixedSize() }
                    }
                }
            }
        }.padding(9).frame(maxWidth: .infinity, alignment: .leading).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
    }
}

private struct KnowledgeManagerPanel: View {
    @ObservedObject var s: IdeStore
    @State private var showResearch = false; @State private var showArchived = false
    var body: some View {
        let h = s.knowledgeHealth
        Card {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text("Ambient Manager").font(inter(14, .semibold))
                    if let h { Text("\(h.activeRules) rules · \(h.activeMemories) memories · \(h.archivedRules + h.archivedMemories) archived").font(inter(11.5)).foregroundStyle(Ink.faint) }
                    Spacer()
                    Button(s.runningConsolidation ? "Running…" : "Run consolidation") { s.runConsolidation() }.buttonStyle(Pill(primary: true)).disabled(s.runningConsolidation)
                }
                if let h, !h.decisions.isEmpty {
                    ForEach(h.decisions) { d in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 6) {
                                Text(d.title).font(inter(13, .semibold)).foregroundStyle(Ink.text)
                                if !d.scope.isEmpty { Tag(text: IdeStore.scopeName(d.scope), color: Ink.muted, fill: Ink.hover).fixedSize() }
                                if d.urgent { Tag(text: "urgent", color: Ink.honey, fill: Ink.honeyBg).fixedSize() }
                            }
                            if !d.summary.isEmpty { Text(d.summary).font(inter(12.5)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true) }
                            if !d.recommendation.isEmpty { Text("Suggested: \(d.recommendation)").font(inter(11.5)).foregroundStyle(Ink.honey) }
                            HStack(spacing: 6) {
                                Button("Keep newer") { s.resolveDecision(d.id, choice: "keep_newer") }.buttonStyle(Pill(primary: true))
                                Button("Keep older") { s.resolveDecision(d.id, choice: "keep_older") }.buttonStyle(Pill())
                                Button("Keep both") { s.resolveDecision(d.id, choice: "keep_both") }.buttonStyle(Pill())
                            }
                        }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                    }
                }
                HStack(spacing: 8) {
                    if let h, !h.archived.isEmpty { Button(showArchived ? "Hide archived (\(h.archived.count))" : "Archived & Undo (\(h.archived.count))") { showArchived.toggle() }.buttonStyle(Pill()) }
                    if let h, !h.research.isEmpty { Button(showResearch ? "Hide research backing" : "Research backing (\(h.research.count))") { showResearch.toggle() }.buttonStyle(Pill()) }
                }
                if showArchived, let h, !h.archived.isEmpty {
                    VStack(alignment: .leading, spacing: 5) {
                        ForEach(h.archived.prefix(15)) { a in
                            HStack(spacing: 8) {
                                Tag(text: a.kind, color: Ink.faint, fill: Ink.hover).fixedSize()
                                Text(a.title).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                                Button("Restore") { s.restoreArchived(a.kind, id: a.itemId) }.buttonStyle(Pill()).fixedSize()
                            }
                        }
                    }.padding(9).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                }
                if showResearch, let h, !h.research.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(h.research) { r in
                            VStack(alignment: .leading, spacing: 3) {
                                Text(r.area).font(inter(12.5, .semibold)).foregroundStyle(Ink.text)
                                Text(r.summary).font(inter(12)).foregroundStyle(Ink.muted).fixedSize(horizontal: false, vertical: true)
                                if !r.sources.isEmpty { Text(r.sources.joined(separator: " · ")).font(mono(10.5)).foregroundStyle(Ink.faint) }
                            }
                        }
                    }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                }
            }.padding(14)
        }.padding(.bottom, 10)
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
    @State private var expandedUsage: Set<Int> = []
    @State private var showManager = false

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
    private var groups: [(scope: String, rules: [RuleItem])] { Self.organize(activeRules, scope: effectiveScope, query: query) }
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

    static func organize(_ rules: [RuleItem], scope: String?, query: String) -> [(scope: String, rules: [RuleItem])] {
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
        let rootCounts = Dictionary(grouping: filtered, by: { IdeStore.rootScope($0.scope) }).mapValues(\.count)
        return Dictionary(grouping: filtered, by: \.scope).map { ($0.key, $0.value) }.sorted { a, b in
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
        Button { tab = idx; selectedScope = nil; confirm = nil } label: {
            HStack(spacing: 6) {
                Text(title).font(inter(13, tab == idx ? .semibold : .medium))
                if count > 0 { Text("\(count)").font(inter(11.5)).foregroundStyle(tab == idx ? Ink.onHoney : Ink.faint).padding(.horizontal, 6).padding(.vertical, 1).background(tab == idx ? Ink.honey : Ink.hover, in: Capsule()) }
            }
            .foregroundStyle(tab == idx ? Ink.text : Ink.muted)
            .padding(.horizontal, 12).frame(height: 30)
            .background(tab == idx ? Ink.on : Color.clear, in: Capsule()).contentShape(Capsule())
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
        let usageOpen = expandedUsage.contains(r.id)
        if r.acks > 0 || exp > 0 {
            let lbl = r.acks > 0 ? "\(r.acks) ack\(r.acks == 1 ? "" : "s") · \(exp) shown" : "0 acks · \(exp) shown"
            let fg = r.acks > 0 ? Ink.muted : (r.unusedNoise ? Ink.honey : Ink.faint), bg = usageOpen ? Ink.on : (r.acks == 0 && r.unusedNoise ? Ink.honeyBg : Ink.hover)
            Button { if usageOpen { expandedUsage.remove(r.id) } else { expandedUsage.insert(r.id); s.loadUsage(kind: "rule", id: r.id) } } label: {
                Tag(text: lbl + (usageOpen ? " ▴" : " ▾"), color: usageOpen ? Ink.text : fg, fill: bg).fixedSize()
            }.buttonStyle(HandPlain()).help("Inspect sessions where this rule was shown or acknowledged")
        } else if !r.isExtension && !hasCheck && r.fails == 0 {
            Text("unused").font(inter(11, .medium)).foregroundStyle(Ink.faint).padding(.horizontal, 7).padding(.vertical, 2)
                .overlay(Capsule().strokeBorder(Ink.line)).fixedSize().help("No recorded rule exposures or acknowledgments yet")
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
            if expandedUsage.contains(r.id) { UsageHistoryDrawer(s: s, kind: "rule", id: r.id).padding(.top, 2) }
        }
        .padding(14).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
    }

    private let gridColumns = [GridItem(.adaptive(minimum: 290, maximum: .infinity), spacing: 12, alignment: .top)]

    var body: some View {
        PageColumn(maxWidth: 1120) {
            HStack(spacing: 8) {
                tabBtn("Agent rules", agentRules.count, 0)
                tabBtn("Meta-extension", siteTweaks.count, 1)
                Spacer(minLength: 8)
                let decCount = s.knowledgeHealth?.decisions.count ?? 0
                Button(decCount > 0 ? "Manager · \(decCount)" : "Manager") { showManager.toggle() }.buttonStyle(Pill(primary: decCount > 0))
                FilterField(prompt: "Filter rules…", text: $query)
            }.padding(.bottom, 12)
            if showManager { KnowledgeManagerPanel(s: s) }
            if tab == 0 {
                HStack(spacing: 8) {
                    Field(prompt: addPrompt, text: $s.ruleInput) { s.addRule(scope: effectiveScope ?? "") }
                    Field(prompt: "Check command (optional)", text: $s.ruleCheck) { s.addRule(scope: effectiveScope ?? "") }.frame(width: 230)
                    Button("Add") { s.addRule(scope: effectiveScope ?? "") }.buttonStyle(Pill(primary: true))
                }.padding(.bottom, 10)
            }
            if scopeSummary.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        filterPill("All", count: activeRules.count, active: effectiveScope == nil) { selectedScope = nil; confirm = nil }
                        ForEach(scopeSummary, id: \.scope) { item in
                            filterPill(IdeStore.scopeName(item.scope), count: item.count, active: effectiveScope == item.scope) {
                                selectedScope = effectiveScope == item.scope ? nil : item.scope; confirm = nil
                            }
                        }
                    }.padding(.vertical, 2)
                }.padding(.bottom, 6)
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
    }
}

// Notes: plain Apple Notes-style two-pane workspace (single font/size, Return=newline, auto-save, zero formatting).
struct HomeView: View {
    @ObservedObject var s: IdeStore
    @State private var filter = ""
    @State private var armedDelete: Int? = nil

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
                                        Text(IdeStore.ago(s.now, n.updated)).font(inter(11)).foregroundStyle(Ink.faint)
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
                        Button { s.reflectOnNotes() } label: {
                            HStack(spacing: 5) {
                                if s.reflecting { Spinner() }
                                Text(s.reflecting ? "Reflecting…" : "Reflect").font(inter(12))
                            }.foregroundStyle(s.reflecting ? Ink.honey : Ink.muted)
                        }.buttonStyle(HandPlain()).disabled(s.reflecting).help("Review your notes, calendar & sleep rhythm to suggest 1-tap next actions")
                    }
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
    }
}

// Agents: + New Agent, who needs you (why and what it needs), who is working, and finished work folded into one Digest line.
struct AgentsPage: View {
    @ObservedObject var s: IdeStore
    @State private var digest = false
    var body: some View {
        let sessions = s.sessions, needs = sessions.filter { $0.focus.status == "needs" }, working = sessions.filter { $0.focus.status == "working" }
        ScrollView {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Button("+ New Agent") { s.newAgent() }.buttonStyle(Pill()).help("Start a new agent")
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
                if s.approvals.isEmpty && needs.isEmpty && working.isEmpty {
                    Text("No active agents").font(inter(14)).foregroundStyle(Ink.faint).padding(.horizontal, 4).padding(.top, 14)
                }
                digestFooter(paused: sessions.filter { IdeStore.pending.contains($0.focus.status) }, done: sessions.filter { $0.focus.status == "done" })
            }
            .frame(maxWidth: 680, alignment: .leading).padding(.horizontal, 32).padding(.vertical, 30).frame(maxWidth: .infinity)
        }.scrollIndicators(.never)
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
                        if !t.project.isEmpty { Tag(text: t.project).fixedSize() }
                        Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                    }
                    if !preview.isEmpty { Text(preview).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
                }.padding(.vertical, 6).frame(minHeight: 36).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(preview.isEmpty ? t.displayTitle : preview)
            if paused { Button("Done") { s.settleTask(t.id) }.buttonStyle(Pill()).help("Close task #\(t.id)") }
        }.padding(.horizontal, 10)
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
                    if !t.project.isEmpty { Tag(text: t.project) }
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
    @State private var query = ""
    @State private var expandedOrigin: String? = nil
    @State private var confirmObj: Int? = nil
    @State private var confirmCred: String? = nil
    @State private var showLearn = false
    @State private var learnDepth = "thorough"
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
    private var learnDepthSummary: String {
        switch learnDepth {
        case "total": return "Recursive multi-hop indexing of recurring defaults, executable playbooks, habits, and 1-sentence delegation simulation across your full history."
        case "exhaustive": return "Multi-year cross-source indexing of recurring choices, workflows, contacts, and operational defaults across devices and accounts."
        default: return "Active apps, accounts, recent work, commitments, and top recurring defaults right now."
        }
    }
    @State private var showAddLogin = false
    @State private var lifeLoading = false
    @State private var credQuery = ""
    @State private var loginSite = ""
    @State private var loginUser = ""
    @State private var loginPass = ""
    @State private var savingLogin = false
    @State private var showMacPw = false
    @State private var macPw = ""
    @State private var expandedUsage: Int? = nil
    @State private var showManager = false
    @ViewBuilder private func originDrawer(_ o: DataOrigin) -> some View {
        let row = { (k: String, v: String, col: Color) in HStack(alignment: .firstTextBaseline, spacing: 8) { Text(k).font(inter(11.5, .semibold)).foregroundStyle(Ink.faint).frame(width: 60, alignment: .leading); Text(v).font(inter(12)).foregroundStyle(col).textSelection(.enabled) } }
        VStack(alignment: .leading, spacing: 6) {
            if !o.source.isEmpty { row("Source", o.source, Ink.text) }
            if !o.sessionTitle.isEmpty { row("Session", o.sessionTitle + (o.recordedAt > 0 ? " · \(IdeStore.ago(s.now, o.recordedAt))" : ""), Ink.muted) }
            if !o.context.isEmpty { row("Context", o.context, Ink.muted) }
            if o.taskId > 0 { Button("Open source session ›") { s.open(task: o.taskId) }.buttonStyle(Pill()).padding(.top, 2) }
        }.padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
    }
    @ViewBuilder private func factRow(_ f: Fact) -> some View {
        let oid = "fact:\(f.id)"
        let open = expandedOrigin == oid
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 14) {
                Text(f.key).font(inter(14, .medium)).frame(width: 170, alignment: .leading)
                VStack(alignment: .leading, spacing: 4) {
                    Text(f.value).font(inter(14)).foregroundStyle(Ink.muted).lineSpacing(3).lineLimit(open ? 20 : 4).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    if !f.origin.isEmpty {
                        HStack(spacing: 6) {
                            Image(systemName: "arrow.turn.down.right").font(.system(size: 10)).foregroundStyle(Ink.faint)
                            Text(f.origin.label.isEmpty ? f.origin.context : f.origin.label).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1)
                            if f.origin.recordedAt > 0 { Text("· \(IdeStore.ago(s.now, f.origin.recordedAt))").font(inter(11.5)).foregroundStyle(Ink.faint) }
                            Spacer(minLength: 4)
                            Text(open ? "Hide origin" : "Origin ›").font(inter(11.5, .medium)).foregroundStyle(Ink.honey)
                        }
                    }
                }
                if f.acks > 0 || f.exposures > 0 {
                    let uOpen = f.memId > 0 && expandedUsage == f.memId
                    let lbl = f.acks > 0 ? "\(f.acks) ack\(f.acks == 1 ? "" : "s") · \(f.exposures) shown" : "\(f.exposures) shown"
                    Button { guard f.memId > 0 else { return }; if uOpen { expandedUsage = nil } else { expandedUsage = f.memId; s.loadUsage(kind: "memory", id: f.memId) } } label: {
                        Tag(text: lbl + (uOpen ? " ▴" : " ▾"), color: uOpen ? Ink.text : (f.acks > 0 ? Ink.muted : Ink.faint), fill: uOpen ? Ink.on : Ink.hover).fixedSize()
                    }.buttonStyle(HandPlain()).help("Inspect sessions where this knowledge entry was shown or acknowledged")
                }
            }
            if f.memId > 0 && expandedUsage == f.memId { UsageHistoryDrawer(s: s, kind: "memory", id: f.memId) }
            if open { originDrawer(f.origin) }
        }.padding(.horizontal, 14).padding(.vertical, 11).contentShape(Rectangle()).onTapGesture { expandedOrigin = open ? nil : oid }
    }
    private func categoryCard(id: String, icon: String, title: String, count: Int, preview: String = "") -> some View {
        Button { category = id; expandedOrigin = nil } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Image(systemName: icon).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.honey)
                    Text(title).font(inter(14, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer()
                    Text("\(count)").font(inter(11.5, .semibold)).foregroundStyle(Ink.muted).padding(.horizontal, 7).padding(.vertical, 2).background(Ink.hover, in: Capsule())
                }
                if !preview.isEmpty {
                    Text(preview).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                }
            }.padding(14).frame(maxWidth: .infinity, alignment: .leading).background(Ink.card, in: RoundedRectangle(cornerRadius: 12)).overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Ink.line)).contentShape(RoundedRectangle(cornerRadius: 12))
        }.buttonStyle(HandPlain()).handCursor()
    }
    var body: some View {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let doms: [(id: String, icon: String, title: String, rows: [Fact])] = [
            ("operating_style", "slider.horizontal.3", "Working Style & Guardrails", s.facts.filter { $0.domain == "operating_style" }),
            ("commitments", "calendar.badge.clock", "Commitments & Schedules", s.facts.filter { $0.domain == "commitments" }),
            ("environment", "wrench.and.screwdriver", "Projects, Tools & Environment", s.facts.filter { $0.domain == "environment" }),
            ("people_orgs", "building.2", "People & Organizations", s.facts.filter { $0.domain == "people_orgs" }),
            ("biography", "book.closed", "Background & Life History", s.facts.filter { $0.domain == "biography" }),
            ("habits_prefs", "sparkles", "Habits, Places & Preferences", s.facts.filter { $0.domain == "habits_prefs" }),
            ("contacts", "person.2", "People & Contacts", s.facts.filter { $0.section == "Contacts" }),
            ("playbooks", "globe", "Site Playbooks", s.facts.filter { $0.section == "Playbooks" }),
        ]
        PageColumn(maxWidth: 1040) {
            HStack(spacing: 10) {
                if category != nil {
                    Button { category = nil; expandedOrigin = nil } label: {
                        HStack(spacing: 4) { Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold)); Text("Knowledge Base").font(inter(13, .medium)) }
                    }.buttonStyle(Pill())
                }
                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass").font(.system(size: 12)).foregroundStyle(Ink.faint)
                    TextField("Search Knowledge Base…", text: $query).textFieldStyle(.plain).font(inter(13))
                    if !query.isEmpty { Button { query = "" } label: { Image(systemName: "xmark.circle.fill").font(.system(size: 12)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()) }
                }.padding(.horizontal, 10).frame(height: 30).background(Ink.card, in: RoundedRectangle(cornerRadius: 9)).overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(Ink.line))
                let decCount = s.knowledgeHealth?.decisions.count ?? 0
                Button("Life OS") { category = category == "life_os" ? nil : "life_os"; if category == "life_os" { s.lifeViewRev += 1 } }.buttonStyle(Pill(primary: category == "life_os")).help("Goal Graph, Knowledge Tree & Quizzes, and Action Queue")
                Button(decCount > 0 ? "Manager · \(decCount)" : "Manager") { showManager.toggle() }.buttonStyle(Pill(primary: decCount > 0))
                Button { showLearn.toggle() } label: {
                    HStack(spacing: 6) { Image(systemName: "sparkles").font(.system(size: 12, weight: .semibold)); Text("Index My Life") }
                }.buttonStyle(Pill(primary: true)).help("Index your recurring defaults, playbooks, and habits so agents can act from 1-sentence commands")
            }.padding(.bottom, 8)
            if showManager { KnowledgeManagerPanel(s: s) }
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
                            ForEach([("thorough", "Broad (~20 min)"), ("exhaustive", "Thorough (~1–2 hr)"), ("total", "Deep (~3–6 hr)")], id: \.0) { id, lbl in
                                Button { learnDepth = id } label: {
                                    Text(lbl).font(inter(12, learnDepth == id ? .semibold : .medium)).foregroundStyle(learnDepth == id ? Ink.onHoney : Ink.muted)
                                        .padding(.horizontal, 10).frame(height: 26).background(learnDepth == id ? Ink.honey : Ink.bg, in: Capsule()).overlay(Capsule().strokeBorder(learnDepth == id ? Ink.honey : Ink.line))
                                }.buttonStyle(HandPlain())
                            }
                        }
                        Text(learnDepthSummary).font(inter(12.5)).foregroundStyle(Ink.text).fixedSize(horizontal: false, vertical: true)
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
                            let goLabel = learnDepth == "total" ? "Start (~3–6 hr)" : (learnDepth == "exhaustive" ? "Start (~1–2 hr)" : "Start (~20 min)")
                            let pInfo = s.providers.first { $0.id == activeLearnProvider }
                            let mList = s.models[activeLearnProvider] ?? (activeLearnModel.isEmpty ? [] : [activeLearnModel])
                            let effList = s.efforts(for: activeLearnProvider, model: activeLearnModel)
                            let curEff = effList.contains(learnEffort) ? learnEffort : (effList.last ?? learnEffort)
                            Button(goLabel) {
                                showLearn = false; let f = learnFocus; learnFocus = ""
                                s.startPersonalAudit(exclude: Array(learnExclude).sorted(), depth: learnDepth, focus: f, continuous: syncOn, provider: activeLearnProvider, model: activeLearnModel, effort: curEff)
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
            if !q.isEmpty {
                let mf = s.facts.filter { "\($0.key) \($0.value) \($0.origin.source) \($0.origin.sessionTitle)".lowercased().contains(q) }
                let mo = s.objects.filter { "\($0.kind) \($0.title) \($0.summary) \($0.text) \($0.origin.source)".lowercased().contains(q) }
                if !mf.isEmpty {
                    SectionLabel(text: "Matching Knowledge", count: mf.count).padding(.leading, -6)
                    Card { ForEach(Array(mf.enumerated()), id: \.element.id) { i, f in if i > 0 { Hair() }; factRow(f) } }
                }
                if !mo.isEmpty {
                    SectionLabel(text: "Matching Captured Data", count: mo.count).padding(.leading, -6)
                    Card { ForEach(Array(mo.prefix(40).enumerated()), id: \.element.id) { i, o in if i > 0 { Hair() }; objectRow(o) } }
                }
                if mf.isEmpty && mo.isEmpty {
                    Text("No entries match “\(query)”.").font(inter(13)).foregroundStyle(Ink.faint).padding(.top, 20)
                }
            } else if category == nil {
                SectionLabel(text: "Your Knowledge").padding(.leading, -6)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 290), spacing: 10)], spacing: 10) {
                    ForEach(doms, id: \.id) { d in
                        categoryCard(id: d.id, icon: d.icon, title: d.title, count: d.rows.count)
                    }
                    categoryCard(id: "vault", icon: "key.fill", title: "Saved Logins & Keychain", count: s.credentials.count)
                }.padding(.bottom, 10)
                if !s.objectKinds.isEmpty {
                    SectionLabel(text: "Captured Data").padding(.leading, -6)
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 290), spacing: 10)], spacing: 10) {
                        ForEach(s.objectKinds) { kc in
                            let first = s.objects.first { $0.kind == kc.kind }
                            let prev = first.map { $0.kind == "transcript" ? String($0.text.prefix(90)) : ($0.title.isEmpty ? $0.summary : $0.title) } ?? ""
                            categoryCard(id: "obj:\(kc.kind)", icon: kc.kind == "transcript" ? "waveform" : (kc.kind == "action_default" ? "bolt.fill" : "doc.text"), title: kc.kind == "action_default" ? "Action Defaults" : kc.kind.replacingOccurrences(of: "_", with: " ").capitalized, count: kc.count, preview: prev)
                        }
                    }
                }
            } else if category == "life_os" {
                ZStack {
                    TaskDashboard(id: 0, version: s.lifeViewRev, loading: $lifeLoading).frame(minHeight: 620)
                    if lifeLoading { Spinner() }
                }.background(Ink.card, in: RoundedRectangle(cornerRadius: 16)).overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(Ink.line))
            } else if category == "vault" {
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
            } else if let cat = category, let dom = doms.first(where: { $0.id == cat }) {
                if cat == "contacts" {
                    let grouped = Dictionary(grouping: dom.rows, by: { $0.group.isEmpty ? "Other" : $0.group }).sorted { $0.value.count != $1.value.count ? $0.value.count > $1.value.count : $0.key < $1.key }
                    ForEach(grouped, id: \.key) { grp, rows in
                        SectionLabel(text: grp, count: rows.count).padding(.leading, -6)
                        Card { ForEach(Array(rows.enumerated()), id: \.element.id) { i, f in if i > 0 { Hair() }; factRow(f) } }
                    }
                } else {
                    SectionLabel(text: dom.title, count: dom.rows.count).padding(.leading, -6)
                    if dom.rows.isEmpty { Text("No entries in \(dom.title) yet.").font(inter(13)).foregroundStyle(Ink.faint).padding(.top, 12) }
                    else { Card { ForEach(Array(dom.rows.enumerated()), id: \.element.id) { i, f in if i > 0 { Hair() }; factRow(f) } } }
                }
            } else if let cat = category, cat.hasPrefix("obj:") {
                let kind = String(cat.dropFirst(4))
                let rows = s.objects.filter { $0.kind == kind }
                SectionLabel(text: kind.replacingOccurrences(of: "_", with: " ").capitalized, count: rows.count).padding(.leading, -6)
                Card { ForEach(Array(rows.enumerated()), id: \.element.id) { i, o in if i > 0 { Hair() }; objectRow(o) } }
            }
        }
    }
    @ViewBuilder private func objectRow(_ o: ObjectItem) -> some View {
        let oid = "obj:\(o.id)"
        let open = expandedOrigin == oid
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    if o.kind == "transcript" {
                        Text(o.text.isEmpty ? o.title : o.text).font(inter(14)).foregroundStyle(Ink.text).lineSpacing(2).lineLimit(4).textSelection(.enabled)
                    } else {
                        HStack(spacing: 6) {
                            Text(o.title.isEmpty ? "#\(o.id)" : o.title).font(inter(14, .medium)).lineLimit(1)
                            if !o.scope.isEmpty { Tag(text: IdeStore.scopeName(o.scope)) }
                            if o.status != "open" { Tag(text: o.status) }
                        }
                        if !o.summary.isEmpty { Text(o.summary).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                    }
                    HStack(spacing: 6) {
                        if !o.origin.isEmpty { Text(o.origin.label.isEmpty ? o.origin.context : o.origin.label).font(inter(11.5)).foregroundStyle(Ink.faint).lineLimit(1) }
                        let when = IdeStore.ago(s.now, o.updated)
                        if !when.isEmpty { Text("· \(when)").font(inter(11.5)).foregroundStyle(Ink.faint) }
                        if !o.origin.isEmpty { Text(open ? "Hide origin" : "Origin ›").font(inter(11.5, .medium)).foregroundStyle(Ink.honey) }
                    }
                }
                Spacer()
                if o.kind == "transcript" { Button("Copy") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(o.text, forType: .string) }.buttonStyle(Pill()) }
                if o.hasView { Button("Open view") { s.openObjectView(o.id) }.buttonStyle(Pill()) }
                DeleteButton(armed: confirmObj == o.id) { if confirmObj == o.id { s.deleteObject(o.id); confirmObj = nil } else { confirmObj = o.id } }
            }
            if open { originDrawer(o.origin) }
        }.padding(.horizontal, 14).padding(.vertical, 11).contentShape(Rectangle()).onTapGesture { if !o.origin.isEmpty { expandedOrigin = open ? nil : oid } }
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
                devRow("wrench.and.screwdriver", "Developer / Full-Autonomy Mode", "Optional power-user toggle: skips takeover confirmation popups (⌃⌥⎋ always reclaims control). Off by default.") {
                    Button(s.developerMode ? "On" : "Enable") { s.setDeveloperMode(!s.developerMode) }.buttonStyle(Pill(primary: s.developerMode))
                }
                ForEach([
                    ("hand.raised", "Accessibility", "Universal app UI control across all Mac apps (zero per-app popups).", s.tccAx, "Privacy_Accessibility"),
                    ("rectangle.dashed.badge.record", "Screen Recording", "Background window capture without stealing focus.", s.tccScreen, "Privacy_ScreenCapture"),
                    ("externaldrive", "Full Disk Access", "Silent local reading of Mail, Messages, Notes, Photos, and Safari.", s.tccFda, "Privacy_AllFiles"),
                    ("terminal", "Developer Tools", "Allows unsigned local builds without Gatekeeper prompts.", true, "Privacy_DevTools"),
                ], id: \.1) { icon, title, desc, ok, pane in
                    Hair()
                    devRow(icon, title, desc) {
                        if pane != "Privacy_DevTools" { Tag(text: ok ? "Granted" : "Off", color: ok ? Ink.good : Ink.honey, fill: ok ? Ink.goodBg : Ink.hover) }
                        Button("Open Settings") { s.openPrivacyPane(pane) }.buttonStyle(Pill())
                    }
                }
            }
            SectionLabel(text: "Browser extension").padding(.leading, -6)
            Card {
                devRow("safari", "Safari", "Built into Hive — turn on once; connects automatically.") { Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill()) }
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
