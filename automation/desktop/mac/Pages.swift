import AppKit
import Foundation
import SwiftUI
// MARK: - Pages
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
        if r.noisy {
            Tag(text: r.overrides > 0 ? "noisy · \(r.overrides) override\(r.overrides == 1 ? "" : "s")" : "noisy", color: Ink.honey, fill: Ink.honeyBg)
                .fixedSize().help("Flagged as not useful \(r.overrides) time\(r.overrides == 1 ? "" : "s")")
        }
        if r.hits > 0 {
            Tag(text: "\(r.hits) hit\(r.hits == 1 ? "" : "s")", color: Ink.faint, fill: Ink.hover).fixedSize().help("Matched \(r.hits) time\(r.hits == 1 ? "" : "s")")
        } else if !r.isExtension && !hasCheck && r.fails == 0 {
            Text("unused").font(inter(11, .medium)).foregroundStyle(Ink.faint).padding(.horizontal, 7).padding(.vertical, 2)
                .overlay(Capsule().strokeBorder(Ink.line)).fixedSize().help("No recorded rule hits yet")
        }
        if r.fails > 0 {
            Tag(text: "\(r.fails) fail\(r.fails == 1 ? "" : "s")", color: Ink.alert, fill: Ink.alertBg).fixedSize().help("Failed \(r.fails) time\(r.fails == 1 ? "" : "s")")
        }
    }

    private func ruleCard(_ r: RuleItem) -> some View {
        let trigs = r.triggers, hasCheck = !r.checkCmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let refs = r.codeRefs, refsOpen = expandedRefs.contains(r.id), hasLeft = !trigs.isEmpty || !refs.isEmpty
        let hasRight = r.noisy || r.hits > 0 || r.fails > 0 || (!r.isExtension && !hasCheck)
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

    var body: some View {
        PageColumn(maxWidth: 1120) {
            HStack(spacing: 8) {
                tabBtn("Agent rules", agentRules.count, 0)
                tabBtn("Meta-extension", siteTweaks.count, 1)
                Spacer(minLength: 8)
                FilterField(prompt: "Filter rules…", text: $query)
            }.padding(.bottom, 12)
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
                        if !s.reflecting { Button { s.reflectNote = "" } label: { Image(systemName: "xmark").font(.system(size: 10)).foregroundStyle(Ink.faint) }.buttonStyle(HandPlain()) }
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
        HStack(spacing: 8) {
            Button { s.open(task: t.id) } label: {
                HStack(spacing: 8) {
                    Text(t.displayTitle).font(inter(13)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 6)
                    Tag(text: t.harness).fixedSize()
                    if !t.device.isEmpty { Tag(text: t.device).fixedSize() }
                    if !t.project.isEmpty { Tag(text: t.project).fixedSize() }
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(11.5)).foregroundStyle(Ink.faint)
                }.frame(minHeight: 34).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).help(t.outcome.isEmpty ? t.displayTitle : t.outcome)
            if paused { Button("Done") { s.settleTask(t.id) }.buttonStyle(Pill()).help("Close task #\(t.id)") }
        }.padding(.horizontal, 10)
    }

    // One live agent: harness, project and a single line of what it is doing; one that needs you says both why and what it needs.
    private func agentRow(_ t: TaskItem) -> some View {
        let warn = t.status == "needs"
        let sub = t.title != t.displayTitle ? t.title : ""
        let line = [sub, t.progress, t.lastLog, t.quote].first { !$0.isEmpty } ?? ""
        let showNeed = !t.need.isEmpty && (t.why.isEmpty || !t.need.localizedCaseInsensitiveContains(t.why.prefix(24)))
        return Button { s.open(task: t.id) } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    if t.status == "working" { Spinner() }
                    Text(t.displayTitle).font(inter(13, .semibold)).foregroundStyle(Ink.text).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(IdeStore.ago(s.now, t.updated)).font(inter(11)).foregroundStyle(Ink.faint)
                }
                if warn {
                    if !t.why.isEmpty { Text(t.why).font(inter(12.5)).foregroundStyle(Ink.text).lineLimit(3) }
                    if showNeed { Text(t.need).font(inter(12.5)).foregroundStyle(Ink.honey).lineLimit(3) }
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
            .background(warn ? Ink.alertBg : Ink.card, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(warn ? Ink.alertLine : Ink.line)).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).help(t.title)
    }
}
struct KnowledgePage: View {
    @ObservedObject var s: IdeStore
    @State private var tab: String
    init(s: IdeStore) { self.s = s; _tab = State(initialValue: s.searchResult.isEmpty ? "all" : s.searchResult) }
    @State private var confirmObj: Int? = nil
    @State private var confirmCred: String? = nil
    @State private var showLearn = false
    @State private var learnFocus = ""
    @State private var learnSteps: [(id: String, title: String, detail: String, on: Bool)] = [
        ("browser_platforms", "Explore browser & saved platforms", "Sign into saved accounts via the vault and read open tabs & active services (strictly read-only)", true),
        ("local_workspace", "Scan local projects, repos & notes", "Inspect active folders, git history, writing voice, and Hive notes", true),
        ("people_calendar", "Map people, calendar & commitments", "Read Calendar, Reminders, Contacts, and recent threads for schedules & key people", true),
        ("knowledge_synthesis", "Synthesize personal knowledge base", "Save durable facts, contacts, and site playbooks into Memory + live Profile Workspace", true),
    ]
    @State private var showAddLogin = false
    @State private var credQuery = ""
    @State private var loginSite = ""
    @State private var loginUser = ""
    @State private var loginPass = ""
    @State private var savingLogin = false
    @State private var showMacPw = false
    @State private var macPw = ""
    var body: some View {
        let baseSecs = ["Facts", "Contacts", "Playbooks"].filter { sec in s.facts.contains { $0.section == sec } }
        let pills = [("all", "All"), ("vault", "Saved Logins")] + baseSecs.map { ($0.lowercased(), $0) } + s.objectKinds.map { ("obj:\($0.kind)", $0.kind.replacingOccurrences(of: "_", with: " ")) }
        PageColumn(maxWidth: 1040) {
            HStack(spacing: 10) {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(pills, id: \.0) { k, lbl in
                            Button { tab = k } label: {
                                Text(lbl).font(inter(12.5, tab == k ? .semibold : .medium)).foregroundStyle(tab == k ? Ink.text : Ink.muted)
                                    .padding(.horizontal, 11).frame(height: 28).background(tab == k ? Ink.on : Ink.card, in: Capsule())
                                    .overlay(Capsule().strokeBorder(tab == k ? Ink.strong : Ink.line))
                            }.buttonStyle(HandPlain())
                        }
                    }.padding(.vertical, 2)
                }
                Button { showLearn.toggle() } label: {
                    HStack(spacing: 6) { Image(systemName: "sparkles").font(.system(size: 12, weight: .semibold)); Text("Learn About Me") }
                }.buttonStyle(Pill(primary: true)).help("Launch agents to learn about you across your browser, projects, and calendar")
            }.padding(.bottom, 6)
            if showLearn {
                Card {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack {
                            Text("Learn About Me").font(inter(15, .semibold))
                            Spacer()
                            Button { showLearn = false } label: { Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(Ink.muted) }.buttonStyle(HandPlain())
                        }
                        Text("Agents inspect your connected browser, saved logins (strictly read-only), local repos, and calendar to build a rich knowledge base for all future work.")
                            .font(inter(12.5)).foregroundStyle(Ink.muted)
                        ForEach(learnSteps.indices, id: \.self) { idx in
                            Button { learnSteps[idx].on.toggle() } label: {
                                HStack(alignment: .top, spacing: 8) {
                                    Image(systemName: learnSteps[idx].on ? "checkmark.square.fill" : "square")
                                        .font(.system(size: 14)).foregroundStyle(learnSteps[idx].on ? Ink.honey : Ink.faint).padding(.top, 2)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(learnSteps[idx].title).font(inter(13, .medium)).foregroundStyle(Ink.text)
                                        Text(learnSteps[idx].detail).font(inter(12)).foregroundStyle(Ink.muted)
                                    }
                                    Spacer()
                                }.contentShape(Rectangle())
                            }.buttonStyle(HandPlain())
                        }
                        TextField("Optional focus (e.g. classes, startups, key people…)", text: $learnFocus)
                            .textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                            .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                        HStack(spacing: 8) {
                            Button("Start learning") {
                                let payload = learnSteps.map { ["id": $0.id, "title": $0.title, "detail": $0.detail, "enabled": $0.on] as [String: Any] }
                                showLearn = false; let f = learnFocus; learnFocus = ""
                                s.startPersonalAudit(steps: payload, focus: f)
                            }.buttonStyle(Pill(primary: true)).disabled(!learnSteps.contains { $0.on })
                            Button("Close") { showLearn = false }.buttonStyle(Pill())
                        }
                    }.padding(14)
                }.padding(.bottom, 8)
            }
            if tab == "all" || tab == "vault" {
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
                                Text(s.macPasswordSaved ? "Saved locally in macOS Keychain — agents can blind-type it for macOS prompts without seeing it." : "Save in macOS Keychain so agents can authenticate macOS prompts blindly.")
                                    .font(inter(12)).foregroundStyle(Ink.muted)
                            }
                            Spacer()
                            Button(showMacPw ? "Cancel" : (s.macPasswordSaved ? "Update" : "Save password")) { showMacPw.toggle(); macPw = "" }.buttonStyle(Pill())
                            if s.macPasswordSaved { Button("Remove") { s.deleteMacPassword() }.buttonStyle(Pill()) }
                        }.padding(.horizontal, 14).padding(.vertical, 11)
                        if showMacPw {
                            Hair()
                            HStack(spacing: 8) {
                                SecureField("Mac login password (stored in macOS Keychain only)", text: $macPw)
                                    .textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                Button("Save to Keychain") {
                                    let pw = macPw; macPw = ""
                                    if s.saveMacPassword(pw) { showMacPw = false }
                                }.buttonStyle(Pill(primary: true)).disabled(macPw.isEmpty)
                            }.padding(.horizontal, 14).padding(.vertical, 10)
                        }
                        if showAddLogin {
                            Hair()
                            VStack(spacing: 8) {
                                HStack(spacing: 8) {
                                    TextField("Website (e.g. github.com)", text: $loginSite).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    TextField("Username or email", text: $loginUser).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                }
                                HStack(spacing: 8) {
                                    SecureField("Password (encrypted; never shown to agents)", text: $loginPass).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 32)
                                        .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                    Button(savingLogin ? "Saving…" : "Save login") {
                                        let (st, us, pw) = (loginSite, loginUser, loginPass)
                                        savingLogin = true; loginPass = ""
                                        Task {
                                            if await s.addCredential(site: st, username: us, password: pw) { loginSite = ""; loginUser = ""; showAddLogin = false }
                                            savingLogin = false
                                        }
                                    }.buttonStyle(Pill(primary: true)).disabled(savingLogin || loginSite.trimmingCharacters(in: .whitespaces).isEmpty || loginPass.isEmpty)
                                }
                            }.padding(.horizontal, 14).padding(.vertical, 10)
                        }
                        if tab != "vault" {
                            Hair()
                            HStack(spacing: 12) {
                                Text(s.credentials.isEmpty ? "No website logins saved in your encrypted vault yet." : "\(s.credentials.count) saved website logins in your encrypted vault — agents can sign in blindly without seeing passwords.")
                                    .font(inter(12.5)).foregroundStyle(Ink.muted)
                                Spacer()
                                if !s.credentials.isEmpty { Button("Manage all ›") { tab = "vault" }.buttonStyle(Pill()) }
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                        } else if s.credentials.isEmpty {
                            Hair()
                            Text("No website logins in your encrypted vault yet. Add a login above so agents can sign into websites automatically without ever seeing your password.")
                                .font(inter(12.5)).foregroundStyle(Ink.faint).padding(.horizontal, 14).padding(.vertical, 11)
                        } else {
                            let q = credQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                            let matched = q.isEmpty ? s.credentials : s.credentials.filter { $0.site.lowercased().contains(q) || $0.username.lowercased().contains(q) || $0.label.lowercased().contains(q) }
                            Hair()
                            HStack(spacing: 8) {
                                TextField("Filter \(s.credentials.count) saved logins…", text: $credQuery).textFieldStyle(.plain).font(inter(13)).padding(.horizontal, 10).frame(height: 30)
                                    .background(Ink.bg, in: RoundedRectangle(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Ink.line))
                                if matched.count > 80 { Text("Showing 80 of \(matched.count)").font(inter(11.5)).foregroundStyle(Ink.faint) }
                            }.padding(.horizontal, 14).padding(.vertical, 9)
                            ForEach(matched.prefix(80)) { c in
                                Hair()
                                HStack(spacing: 12) {
                                    if c.kind == "card" {
                                        Text(c.label).font(inter(14, .medium)).frame(width: 170, alignment: .leading)
                                        Text("\(c.brand) •••• \(c.last4)").font(inter(13.5)).foregroundStyle(Ink.muted)
                                        Spacer()
                                    } else {
                                        Text(c.site).font(inter(14, .medium)).frame(width: 210, alignment: .leading).lineLimit(1)
                                        Text(c.username.isEmpty ? "(no username)" : c.username).font(inter(13.5)).foregroundStyle(Ink.muted).lineLimit(1)
                                        Spacer()
                                        DeleteButton(armed: confirmCred == c.id) {
                                            if confirmCred == c.id { s.removeCredential(c); confirmCred = nil } else { confirmCred = c.id }
                                        }
                                    }
                                }.padding(.horizontal, 14).padding(.vertical, 9)
                            }
                        }
                    }
                }.padding(.bottom, 6)
            }
            ForEach(["Facts", "Contacts", "Playbooks"], id: \.self) { section in
                let rows = s.facts.filter { $0.section == section }
                if !rows.isEmpty && (tab == "all" || tab == section.lowercased()) {
                    SectionLabel(text: section).padding(.leading, -6)
                    Card {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { i, f in
                            if i > 0 { Hair() }
                            HStack(alignment: .firstTextBaseline, spacing: 14) {
                                Text(f.key).font(inter(14, .medium)).frame(width: 170, alignment: .leading)
                                Text(f.value).font(inter(14)).foregroundStyle(Ink.muted).lineSpacing(3).lineLimit(6).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                        }
                    }
                }
            }
            ForEach(s.objectKinds) { kc in
                let rows = s.objects.filter { $0.kind == kc.kind }
                if !rows.isEmpty && (tab == "all" || tab == "obj:\(kc.kind)") {
                    SectionLabel(text: kc.kind.replacingOccurrences(of: "_", with: " "), count: kc.count).padding(.leading, -6)
                    Card {
                        ForEach(Array(rows.enumerated()), id: \.element.id) { i, o in
                            if i > 0 { Hair() }
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 3) {
                                    if o.kind == "transcript" {
                                        Text(o.text.isEmpty ? o.title : o.text).font(inter(14)).foregroundStyle(Ink.text).lineSpacing(2).lineLimit(4).textSelection(.enabled)
                                        let when = IdeStore.ago(s.now, o.updated)
                                        if !when.isEmpty { Text(when).font(inter(11.5)).foregroundStyle(Ink.faint) }
                                    } else {
                                        HStack(spacing: 6) {
                                            Text(o.title.isEmpty ? "#\(o.id)" : o.title).font(inter(14, .medium)).lineLimit(1)
                                            if !o.scope.isEmpty { Tag(text: IdeStore.scopeName(o.scope)) }
                                            if o.status != "open" { Tag(text: o.status) }
                                        }
                                        if !o.summary.isEmpty { Text(o.summary).font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                                    }
                                }
                                Spacer()
                                if o.kind == "transcript" {
                                    Button("Copy") {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(o.text, forType: .string)
                                    }.buttonStyle(Pill())
                                }
                                if o.hasView { Button("Open view") { s.openObjectView(o.id) }.buttonStyle(Pill()) }
                                DeleteButton(armed: confirmObj == o.id) { if confirmObj == o.id { s.deleteObject(o.id); confirmObj = nil } else { confirmObj = o.id } }
                            }.padding(.horizontal, 14).padding(.vertical, 11)
                        }
                    }
                }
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
    var body: some View {
        PageColumn {
            SectionLabel(text: "Connect another device").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "link").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Peer-to-peer pairing link").font(inter(14, .medium))
                        Text(s.pairTicket.isEmpty ? "Starting P2P endpoint…" : s.pairTicket).font(.system(size: 11.5, design: .monospaced)).foregroundStyle(Ink.faint).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    Button("Copy link") { s.copyPairTicket() }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                    Button("New code") { s.loadPairTicket(rotate: true) }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
                Hair()
                if s.vmConnected {
                    HStack(spacing: 12) {
                        Image(systemName: "cloud").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("24/7 Cloud VM").font(inter(14, .medium))
                            Text("Agents run on your connected cloud server even when your laptop is asleep.").font(inter(12)).foregroundStyle(Ink.faint)
                        }
                        Spacer()
                        Tag(text: "Connected", color: Ink.good, fill: Ink.goodBg)
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                } else {
                    HStack(spacing: 12) {
                        Image(systemName: "cloud").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("24/7 Cloud VM (Free on Oracle)").font(inter(14, .medium))
                            Text("Zero SSH or firewall setup — copies your link and auto-pairs over P2P. If Free ARM is full, use the auto-retry script in Oracle Cloud Shell.").font(inter(12)).foregroundStyle(Ink.faint)
                        }
                        Spacer()
                        Button("Deploy to Oracle") {
                            s.copyPairTicket()
                            if let u = URL(string: "https://cloud.oracle.com/resourcemanager/stacks/create?zipUrl=https://github.com/agenticaiuw/hive/releases/download/latest/hive-oracle-stack.zip") { NSWorkspace.shared.open(u) }
                            s.flash("Pairing link copied — paste it in Oracle Resource Manager and click Create.")
                        }.buttonStyle(Pill(primary: true)).disabled(s.pairTicket.isEmpty)
                        Button("Copy retry script") {
                            let cmd = "curl -fsSL https://raw.githubusercontent.com/agenticaiuw/hive/main/cloud/vm/provision.sh | bash -s -- '\(s.pairTicket)'"
                            NSPasteboard.general.clearContents(); NSPasteboard.general.setString(cmd, forType: .string)
                            s.flash("Copied — paste into Oracle Cloud Shell (>_) to auto-retry until Free ARM opens.")
                        }.buttonStyle(Pill()).disabled(s.pairTicket.isEmpty)
                    }.padding(.horizontal, 14).padding(.vertical, 12)
                }
            }.onAppear { if s.pairTicket.isEmpty { s.loadPairTicket(rotate: false) } }
            SectionLabel(text: "Voice & Dictation").padding(.leading, -6)
            Card {
                let localReady = VoiceEngine.shared.localReady
                let vmReady = voice.vmInstalled == true
                let ready = localReady || vmReady
                let statusText = localReady ? (vmReady ? "Local & Server ready" : "Local Parakeet ready") : (vmReady ? "Server Parakeet ready" : "Local model not installed")
                let routeControls = HStack(spacing: 6) {
                    Text("Run on:").font(inter(12)).foregroundStyle(Ink.faint)
                    filterPill("Local", active: voice.runOn == "local") { saveVoice(runOn: "local") }.disabled(savingVoice)
                    filterPill("Server", active: voice.runOn == "vm") { saveVoice(runOn: "vm") }.disabled(savingVoice)
                    Button { saveVoice(autoPaste: !voice.autoPaste) } label: {
                        HStack(spacing: 5) {
                            Image(systemName: voice.autoPaste ? "checkmark.square.fill" : "square")
                                .font(.system(size: 13)).foregroundStyle(voice.autoPaste ? Ink.honey : Ink.faint)
                            Text("Auto-paste").font(inter(12.5, .medium)).foregroundStyle(Ink.text)
                        }.padding(.horizontal, 6).frame(height: 28).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).disabled(savingVoice)
                }
                let voiceInfo = HStack(spacing: 12) {
                    Image(systemName: "mic").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text("Parakeet dictation").font(inter(14, .medium))
                            Tag(text: ready ? "Ready" : "Not installed", color: ready ? Ink.good : Ink.faint, fill: ready ? Ink.goodBg : Ink.hover)
                        }
                        Text("\(statusText) · Route: \(voice.runOn == "vm" ? "Server" : voice.runOn == "local" ? "Local" : "Auto")").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { voiceInfo; Spacer(minLength: 8); routeControls }
                    VStack(alignment: .leading, spacing: 10) { voiceInfo; routeControls.padding(.leading, 36) }
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Browser extension").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "safari").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Safari").font(inter(14, .medium))
                        Text("Built into Hive — turn on once; connects automatically.").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    Button("Enable Safari Extension") { s.enableSafariExtension() }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
                Hair()
                HStack(spacing: 12) {
                    Image(systemName: "globe").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Chrome, Edge, or Brave").font(inter(14, .medium))
                        Text("Bundled inside Hive — click Set Up, then Load unpacked (connects automatically).").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    Button("Set Up Chrome Extension") { s.getChromeExtension() }.buttonStyle(Pill())
                }.padding(.horizontal, 14).padding(.vertical, 12)
            }
            SectionLabel(text: "Hive Server").padding(.leading, -6)
            Card {
                HStack(spacing: 12) {
                    Image(systemName: "server.rack").font(.system(size: 15)).foregroundStyle(Ink.muted).frame(width: 24)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Automatic server updates").font(inter(14, .medium))
                        Text("Hive Server updates itself automatically when idle.").font(inter(12)).foregroundStyle(Ink.faint)
                    }
                    Spacer()
                    Tag(text: "Auto", color: Ink.good, fill: Ink.goodBg)
                }.padding(.horizontal, 14).padding(.vertical, 12)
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
