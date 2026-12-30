import AppKit
import Darwin
import EventKit
import Foundation
import SwiftUI
import UserNotifications
// MARK: - EventKit Helper (`HiveIDE apple <json>`)

// Picks an explicit calendar, or a dedicated "Hive" calendar (creating it once) so Hive never dumps blocks into specialized calendars like "Exam".
private func hiveCalendar(in store: EKEventStore, entity: EKEntityType, preferred: String, fallback: EKCalendar?) -> EKCalendar? {
    let all = store.calendars(for: entity).filter(\.allowsContentModifications), want = preferred.trimmingCharacters(in: .whitespacesAndNewlines)
    if !want.isEmpty, let hit = all.first(where: { $0.title.caseInsensitiveCompare(want) == .orderedSame }) { return hit }
    if let hive = all.first(where: { $0.title.caseInsensitiveCompare("Hive") == .orderedSame }) { return hive }
    if let src = fallback?.source ?? store.sources.first(where: { $0.sourceType == .calDAV || $0.sourceType == .local }) {
        let c = EKCalendar(for: entity, eventStore: store); c.title = "Hive"; c.source = src
        if (try? store.saveCalendar(c, commit: true)) != nil { return c }
    }
    return fallback
}
func hiveEventCalendar(in store: EKEventStore, preferred: String = "") -> EKCalendar? { hiveCalendar(in: store, entity: .event, preferred: preferred, fallback: store.defaultCalendarForNewEvents) }
func hiveReminderList(in store: EKEventStore, preferred: String = "") -> EKCalendar? { hiveCalendar(in: store, entity: .reminder, preferred: preferred, fallback: store.defaultCalendarForNewReminders()) }

func tagHiveAppleItem(title: String, notes: String) -> (String, String) {
    let rawT = title.trimmingCharacters(in: .whitespacesAndNewlines)
    let lowT = rawT.lowercased()
    let taggedTitle = rawT.isEmpty || lowT.hasPrefix("[hive]") || lowT.hasPrefix("hive:") ? rawT : "[Hive] \(rawT)"
    let rawN = notes.trimmingCharacters(in: .whitespacesAndNewlines)
    let lowN = rawN.lowercased()
    let hasMarker = lowN.contains("created by hive") || lowN.contains("hive assignment id:") || lowN.contains("hive exam id:")
    let taggedNotes = hasMarker ? rawN : (rawN.isEmpty ? "Created by Hive" : "\(rawN)\nCreated by Hive")
    return (taggedTitle, taggedNotes)
}

func runAppleEventKit(_ raw: String) {
    let req = (try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]) ?? [:]
    let act = (req["action"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let store = EKEventStore(), iso = ISO8601DateFormatter(), isoF = ISO8601DateFormatter()
    isoF.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    func emit(_ o: [String: Any]) { if let d = safeJSONData(o) { print(String(decoding: d, as: UTF8.self)) } }
    func s(_ k: String) -> String { (req[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    func dt(_ k: String) -> Date? {
        var t = s(k); guard !t.isEmpty else { return nil }
        if t.count >= 16, let i10 = t.index(t.startIndex, offsetBy: 10, limitedBy: t.endIndex), t[i10] == "T" {
            let i16 = t.index(t.startIndex, offsetBy: 16)
            if i16 == t.endIndex || ["Z", "z", "+", "-"].contains(t[i16]) { t.insert(contentsOf: ":00", at: i16) }
        }
        return isoF.date(from: t) ?? iso.date(from: t) ?? iso.date(from: t + "T09:00:00Z")
    }
    func cal(_ e: EKEntityType, _ k: String) -> EKCalendar? { let w = s(k).lowercased(); return w.isEmpty ? nil : store.calendars(for: e).first { $0.title.lowercased() == w } }
    func fetchRem(_ cs: [EKCalendar]?) -> [EKReminder] {
        let sem = DispatchSemaphore(value: 0); var out: [EKReminder] = []
        store.fetchReminders(matching: store.predicateForReminders(in: cs)) { out = $0 ?? []; sem.signal() }
        _ = sem.wait(timeout: .now() + 15); return out
    }
    let isEv = act.contains("event"), ent: EKEntityType = isEv ? .event : .reminder
    let authSt = EKEventStore.authorizationStatus(for: ent)
    if authSt != .fullAccess {
        if authSt == .denied || authSt == .restricted { emit(["error": "macOS denied \(isEv ? "Calendars" : "Reminders") access."]); return }
        let sem = DispatchSemaphore(value: 0); var ok = false, msg = ""
        let cb: (Bool, Error?) -> Void = { g, e in ok = g; msg = e?.localizedDescription ?? ""; sem.signal() }
        if isEv { store.requestFullAccessToEvents(completion: cb) } else { store.requestFullAccessToReminders(completion: cb) }
        _ = sem.wait(timeout: .now() + 25)
        if !ok { emit(["error": msg.isEmpty ? "Permission denied." : msg]); return }
    }
    let lim = max(1, min((req["limit"] as? Int) ?? 50, 100))
    do {
        switch act {
        case "list_reminders":
            let inc = (req["include_completed"] as? Bool) ?? false
            let items: [[String: Any]] = fetchRem(cal(.reminder, "list").map { [$0] }).compactMap { r in
                guard inc || !r.isCompleted else { return nil }
                let due = r.dueDateComponents.flatMap { Calendar.current.date(from: $0) }.map { iso.string(from: $0) } ?? ""
                return ["external_id": r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier, "title": r.title ?? "", "list": r.calendar.title, "due": due, "completed": r.isCompleted, "priority": r.priority, "notes": String((r.notes ?? "").prefix(300))]
            }.prefix(lim).map { $0 }
            emit(["ok": true, "count": items.count, "reminders": items])
        case "create_reminder":
            guard !s("title").isEmpty, let c = hiveReminderList(in: store, preferred: s("list")) else { emit(["error": "Missing title or list."]); return }
            let taggedRem = tagHiveAppleItem(title: s("title"), notes: (req["notes"] as? String) ?? "")
            let r = EKReminder(eventStore: store); r.title = taggedRem.0; r.calendar = c
            r.notes = taggedRem.1
            if let p = req["priority"] as? Int { r.priority = p }
            if !s("due").isEmpty {
                guard let d = dt("due") else { emit(["error": "Invalid due date."]); return }
                r.dueDateComponents = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: d)
            }
            try store.save(r, commit: true)
            emit(["ok": true, "external_id": r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier, "title": r.title ?? "", "list": c.title])
        case "complete_reminder", "delete_reminder":
            let wid = s("external_id"), wt = s("title").lowercased()
            let hits = fetchRem(nil).filter { r in wid.isEmpty ? (r.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == wt : (r.calendarItemExternalIdentifier == wid || r.calendarItemIdentifier == wid) }
            guard let r = hits.first else { emit(["error": "Reminder not found."]); return }
            if hits.count > 1 && wid.isEmpty { emit(["error": "Multiple matches; pass external_id."]); return }
            let ext = r.calendarItemExternalIdentifier ?? r.calendarItemIdentifier
            if act == "delete_reminder" { try store.remove(r, commit: true); emit(["ok": true, "deleted": ext]) }
            else { r.isCompleted = (req["completed"] as? Bool) ?? true; try store.save(r, commit: true); emit(["ok": true, "external_id": ext, "completed": r.isCompleted]) }
        case "list_events":
            let st = dt("start") ?? Date(), en = dt("end") ?? st.addingTimeInterval(7 * 86400)
            let evs = store.events(matching: store.predicateForEvents(withStart: st, end: en, calendars: cal(.event, "calendar").map { [$0] })).prefix(lim).map { e -> [String: Any] in
                ["external_id": e.calendarItemExternalIdentifier ?? e.eventIdentifier ?? "", "title": e.title ?? "", "calendar": e.calendar.title, "start": iso.string(from: e.startDate), "end": iso.string(from: e.endDate), "all_day": e.isAllDay, "location": e.location ?? "", "notes": String((e.notes ?? "").prefix(300))]
            }
            let localIso = ISO8601DateFormatter(); localIso.timeZone = .current
            emit(["ok": true, "count": evs.count, "tz": TimeZone.current.identifier, "tz_offset_secs": TimeZone.current.secondsFromGMT(), "weekday": Calendar.current.component(.weekday, from: Date()), "local_now": localIso.string(from: Date()), "events": Array(evs)])
        case "create_event":
            guard !s("title").isEmpty, let st = dt("start"), let en = dt("end"), let c = hiveEventCalendar(in: store, preferred: s("calendar")) else { emit(["error": "Missing title/start/end/calendar."]); return }
            let taggedEv = tagHiveAppleItem(title: s("title"), notes: (req["notes"] as? String) ?? "")
            let e = EKEvent(eventStore: store); e.title = taggedEv.0; e.startDate = st; e.endDate = en; e.isAllDay = (req["all_day"] as? Bool) ?? false; e.calendar = c
            if let l = req["location"] as? String { e.location = l }
            e.notes = taggedEv.1
            try store.save(e, span: .thisEvent, commit: true)
            emit(["ok": true, "external_id": e.calendarItemExternalIdentifier ?? e.eventIdentifier ?? "", "title": e.title ?? "", "calendar": c.title])
        case "delete_event":
            let wid = s("external_id")
            guard let e = store.event(withIdentifier: wid) ?? (store.calendarItems(withExternalIdentifier: wid).first as? EKEvent) else { emit(["error": "Event not found."]); return }
            try store.remove(e, span: .thisEvent, commit: true); emit(["ok": true, "deleted": wid])
        default: emit(["error": "Unsupported action: \(act)"])
        }
    } catch { emit(["error": error.localizedDescription]) }
}
// MARK: - Window

struct ContentView: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        CalmRailV5RootView(s: s)
            .frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
        .disabled(s.searching || s.pendingRetire != nil || s.pendingArchiveProject != nil || s.pendingRename != nil || s.pendingTtsDownload != nil)
        .overlay {
            if s.searching {
                Color.black.opacity(0.45).onTapGesture { s.searching = false }
                WorkspaceSearch(s: s)
            } else if let req = s.pendingTtsDownload {
                ModalBackdrop(onDismiss: { s.pendingTtsDownload = nil }) {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Download natural Read Aloud voice?").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Text("Kokoro TTS (~\(req.sizeMb) MB, one-time) sounds much clearer than macOS system speech and runs privately on your Mac.")
                            .font(Ink.bodyFont).foregroundStyle(Ink.muted).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            Spacer()
                            Button("Use System Voice") { s.useSystemVoiceAndSpeak() }.buttonStyle(Pill())
                            Button("Download & Listen") { s.downloadTtsAndSpeak() }.buttonStyle(Pill(primary: true))
                        }
                    }
                    .padding(20).frame(width: 420).background(Ink.card)
                }
            } else if let req = s.pendingRetire {
                ModalBackdrop(onDismiss: { s.pendingRetire = nil }) {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Retire session?").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Text("Stops “\(req.title)” and removes all of its open or waiting tasks from Hive Home. Files on disk are not touched.")
                            .font(Ink.bodyFont).foregroundStyle(Ink.muted).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            Spacer()
                            Button("Cancel") { s.pendingRetire = nil }.buttonStyle(Pill())
                            Button {
                                s.retireTask(req.id, title: req.title, confirm: false)
                            } label: {
                                Text("Retire session").font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.alert)
                                    .padding(.horizontal, 14).frame(height: 32)
                                    .background(Ink.alertBg, in: Capsule())
                                    .overlay(Capsule().strokeBorder(Ink.alertLine))
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                    }
                    .padding(20).frame(width: 400).background(Ink.card)
                }
            } else if let req = s.pendingArchiveProject {
                ModalBackdrop(onDismiss: { s.pendingArchiveProject = nil }) {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Archive project?").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Text("Hides “\(req.title)” from the sidebar and archives its project tasks in Hive. Files on disk are not touched.")
                            .font(Ink.bodyFont).foregroundStyle(Ink.muted).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            Spacer()
                            Button("Cancel") { s.pendingArchiveProject = nil }.buttonStyle(Pill())
                            Button {
                                s.archiveProject(slug: req.slug, title: req.title, hasTasks: req.hasTasks, confirm: false)
                            } label: {
                                Text("Archive project").font(Ink.bodyFont(.semibold)).foregroundStyle(Ink.alert)
                                    .padding(.horizontal, 14).frame(height: 32)
                                    .background(Ink.alertBg, in: Capsule())
                                    .overlay(Capsule().strokeBorder(Ink.alertLine))
                            }.buttonStyle(HandPlain()).handCursor()
                        }
                    }
                    .padding(20).frame(width: 400).background(Ink.card)
                }
            } else if let ren = s.pendingRename {
                ModalBackdrop(onDismiss: { s.pendingRename = nil }) {
                    VStack(alignment: .leading, spacing: 14) {
                        Text("Rename session").font(Ink.subheadFont).foregroundStyle(Ink.text)
                        Field(prompt: ren.displayTitle, text: $s.renameDraft) { s.commitRenameTask() }
                        HStack(spacing: 10) {
                            Spacer()
                            Button("Cancel") { s.pendingRename = nil }.buttonStyle(Pill())
                            Button("Save name") { s.commitRenameTask() }.buttonStyle(Pill(primary: true))
                        }
                    }
                    .padding(20).frame(width: 400).background(Ink.card)
                }
            }
        }
        .foregroundStyle(Ink.text).font(Ink.bodyFont).tint(Ink.honey).preferredColorScheme(.dark).ignoresSafeArea()
    }
}

struct WorkspaceSearchHit: Identifiable, Equatable {
    let id, kind, project, title, snippet, matchedIn, status: String; let taskId: Int; let at: Int64; var navTarget = ""
    var kindLabel: String { ["prompt": "Prompt", "outcome": "Outcome", "task": "Task", "rule": "Rule", "knowledge": "Knowledge", "project": "Project", "session": "Session", "view": "Home"][kind] ?? kind.capitalized }
    var dedupKey: String { (kind == "task" || kind == "outcome") && taskId > 0 ? "task:\(taskId)" : id }
}
extension IdeStore {
    func searchWorkspace(query: String, project: String?, limit: Int = 40) async -> [WorkspaceSearchHit]? {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines); guard !q.isEmpty else { return [] }
        let ok = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        var path = "/api/search?q=\(q.addingPercentEncoding(withAllowedCharacters: ok) ?? q)&limit=\(max(1, min(limit, 100)))"
        if let p = project?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty { path += "&project=\(p.addingPercentEncoding(withAllowedCharacters: ok) ?? p)" }
        guard let res = await api("GET", path, timeout: 10, idempotent: true, silent: true) as? [String: Any], let rows = res["results"] as? [[String: Any]] else { return nil }
        return rows.compactMap { r in guard let id = r["id"] as? String, !id.isEmpty else { return nil }; return WorkspaceSearchHit(id: id, kind: (r["kind"] as? String ?? "task").lowercased(), project: r["project"] as? String ?? "", title: r["title"] as? String ?? "", snippet: r["snippet"] as? String ?? "", matchedIn: r["matched_in"] as? String ?? "", status: r["status"] as? String ?? "", taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, at: (r["at"] as? NSNumber)?.int64Value ?? 0) }
    }
}
struct WorkspaceSearch: View {
    @ObservedObject var s: IdeStore
    @State private var query = ""; @State private var remoteHits: [WorkspaceSearchHit] = []; @State private var remoteQuery = ""; @State private var isLoading = false; @State private var searchTask: Task<Void, Never>? = nil; @FocusState private var focused: Bool
    private var activeProjectSlug: String? { IdeStore.rightPanelScopeProjectSlug(s.rightPanelScopeKey) ?? (s.selectedProject.isEmpty ? nil : s.selectedProject) }
    private static func matchesTokens(_ text: String, _ tokens: [String]) -> Bool { let low = text.lowercased(); return tokens.allSatisfy { t in low.contains(t) || (t.count >= 5 && t.hasSuffix("ed") && low.contains(String(t.dropLast()))) || (t.count >= 6 && t.hasSuffix("ing") && low.contains(String(t.dropLast(3)))) || (t.count >= 5 && t.hasSuffix("s") && low.contains(String(t.dropLast()))) } }
    private func localHits(for raw: String) -> [WorkspaceSearchHit] {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines), tokens = trimmed.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init).filter { !$0.isEmpty }; var out: [WorkspaceSearchHit] = []
        for (l, d, tg) in [("Home", "Waiting on you and ready to review", "home")] where Self.matchesTokens("\(l) \(d)", tokens) { out.append(.init(id: "view:\(tg)", kind: "view", project: "", title: l, snippet: d, matchedIn: "nav", status: "", taskId: 0, at: 0, navTarget: tg)) }
        for p in s.cachedFolderProjects where Self.matchesTokens("\(p.label) \(p.slug)", tokens) { out.append(.init(id: "proj:\(p.slug.lowercased())", kind: "project", project: p.slug, title: p.label, snippet: "", matchedIn: "project", status: "", taskId: 0, at: p.lastOutcomeAt)) }
        for g in s.sessions { let t = g.focus; if Self.matchesTokens([g.title, t.hiveTitle, t.title, t.agentName, t.project, s.sessionTag(for: t)?.name ?? "", t.sourceLabel].joined(separator: " "), tokens) { out.append(.init(id: "sess:\(g.id)", kind: "session", project: t.project, title: g.title, snippet: "", matchedIn: "session", status: t.status, taskId: t.id, at: t.updated)) } }
        guard !trimmed.isEmpty else { return out }
        for t in s.allTasks where Self.matchesTokens("#\(t.id) \(t.project) \(t.title) \(t.quote) \(t.outcome)", tokens) { let o = !t.outcome.isEmpty && Self.matchesTokens(t.outcome, tokens) && !Self.matchesTokens(t.title, tokens); out.append(.init(id: "task:\(t.id)", kind: o ? "outcome" : "task", project: t.project, title: t.title.isEmpty ? (s.developerMode ? "#\(t.id)" : "Task") : t.title, snippet: String((o ? t.outcome : t.quote).prefix(140)), matchedIn: o ? "outcome" : "title", status: t.status, taskId: t.id, at: t.updated)) }
        for r in s.rules where Self.matchesTokens("R\(r.id) \(r.text) \(r.scope) \(r.codeRefs.map(\.label).joined(separator: " "))", tokens) { out.append(.init(id: "rule:\(r.id)", kind: "rule", project: "", title: r.text, snippet: r.scope, matchedIn: "rule", status: "active", taskId: 0, at: 0, navTarget: "r\(r.id)")) }
        for f in s.facts where Self.matchesTokens("\(f.key) \(f.value)", tokens) { out.append(.init(id: "fact:\(f.domain):\(f.key)", kind: "knowledge", project: "", title: f.key, snippet: f.value, matchedIn: "knowledge", status: f.section, taskId: 0, at: 0, navTarget: f.domain)) }
        for o in s.objects where Self.matchesTokens("\(o.kind) \(o.title) \(o.summary)", tokens) { out.append(.init(id: "obj:\(o.id)", kind: "knowledge", project: "", title: o.title.isEmpty ? o.kind : o.title, snippet: o.summary, matchedIn: "knowledge", status: o.kind, taskId: 0, at: 0, navTarget: "obj:\(o.kind)")) }
        return out
    }
    private var displayedHits: [WorkspaceSearchHit] { let tr = query.trimmingCharacters(in: .whitespacesAndNewlines), loc = localHits(for: tr); guard !tr.isEmpty, remoteQuery == tr, !remoteHits.isEmpty else { return loc }; var seen = Set<String>(), merged: [WorkspaceSearchHit] = []; for h in remoteHits + loc where seen.insert(h.dedupKey).inserted { merged.append(h) }; return merged }
    private func openHit(_ h: WorkspaceSearchHit) {
        s.searching = false
        switch h.kind {
        case "task", "outcome": if h.taskId > 0 { s.requestOpenTaskOverlay(h.taskId) }
        case "prompt": if !h.project.isEmpty { s.requestWorkspaceRoute("project:\(h.project):prompts") } else if h.taskId > 0 { s.requestOpenTaskOverlay(h.taskId) }
        case "rule": s.show(.rules, result: h.navTarget.isEmpty ? h.id.replacingOccurrences(of: "rule:", with: "r") : h.navTarget)
        case "knowledge": s.show(.knowledge, result: h.navTarget)
        case "project": s.requestWorkspaceRoute("project:\(h.project)")
        case "session": if h.taskId > 0 { s.openAgentView(forTaskId: h.taskId) }
        default: s.requestWorkspaceRoute(h.navTarget.isEmpty ? "home" : h.navTarget)
        }
    }
    private func scheduleRemoteSearch(_ raw: String) {
        searchTask?.cancel(); let tr = raw.trimmingCharacters(in: .whitespacesAndNewlines); guard !tr.isEmpty else { remoteHits = []; remoteQuery = ""; isLoading = false; return }
        isLoading = true; let proj = activeProjectSlug
        searchTask = Task { try? await Task.sleep(nanoseconds: 150_000_000); guard !Task.isCancelled else { return }; let hits = await s.searchWorkspace(query: tr, project: proj, limit: 40); guard !Task.isCancelled else { return }; remoteHits = hits ?? []; remoteQuery = tr; isLoading = false }
    }
    private func rowView(_ h: WorkspaceSearchHit) -> some View {
        let projLabel = h.project.isEmpty ? "" : CalmRailModel.projectLabel(for: h.project, projects: s.projects)
        return Button { openHit(h) } label: {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Tag(text: h.kindLabel).fixedSize()
                    if !projLabel.isEmpty { Text(projLabel).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).padding(.horizontal, 6).padding(.vertical, 1).background(Ink.bg, in: RoundedRectangle(cornerRadius: 5)).overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(Ink.line)).lineLimit(1) }
                    if s.developerMode && h.taskId > 0 && (h.kind == "task" || h.kind == "outcome") { Text("#\(h.taskId)").font(mono(11)).foregroundStyle(Ink.faint) }
                    Spacer(minLength: 4)
                }
                Text(h.title).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).lineLimit(2).multilineTextAlignment(.leading)
                if !h.snippet.isEmpty { Text(h.snippet).font(Ink.metaFont).foregroundStyle(Ink.muted).lineLimit(2).multilineTextAlignment(.leading) }
            }.padding(.horizontal, 10).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }.buttonStyle(HandPlain()).handCursor()
    }
    var body: some View {
        let rows = displayedHits
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(Ink.muted)
                TextField("Search prompts, tasks, outcomes, rules, and Knowledge Base", text: $query).textFieldStyle(.plain).focused($focused).onSubmit { if let first = rows.first { openHit(first) } }
                if isLoading { Spinner() }
                IconButton(icon: "xmark", help: "Close") { s.searching = false }
            }.padding(.horizontal, 8)
            Hair()
            ScrollView { LazyVStack(alignment: .leading, spacing: 2) { if rows.isEmpty { Text(isLoading ? "Searching…" : "No matching prompts, tasks, or outcomes").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(12) } else { ForEach(rows) { rowView($0) } } } }.scrollIndicators(.never)
        }.padding(14).frame(width: 620, height: 460).background(Ink.card, in: RoundedRectangle(cornerRadius: 20)).overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(Ink.strong)).shadow(radius: 30)
        .onAppear { focused = true; s.refreshState() }.onChange(of: query) { _, next in scheduleRemoteSearch(next) }.onDisappear { searchTask?.cancel() }.onExitCommand { s.searching = false }
    }
}
// Connection/permission banners above the workspace.
struct ConnectionBanner: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        VStack(spacing: 8) {
            if s.savedVmBackup != nil {
                HStack(spacing: 12) {
                    Image(systemName: "arrow.triangle.2.circlepath.circle").font(.system(size: 18, weight: .medium)).foregroundStyle(Ink.honey)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Running on local Mac server").font(inter(13.5, .semibold))
                        Text("Your Cloud VM data is still safe on your VM.").font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    Button { s.reconnectToCloudVM() } label: { HStack(spacing: 6) { if s.reconnecting { Spinner() }; Text("Reconnect to Cloud VM") } }.buttonStyle(Pill(primary: true)).disabled(s.reconnecting)
                }.padding(.horizontal, 14).padding(.vertical, 10).background(Ink.card, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.line))
            }
            if !s.serverOnline {
                let detail = [s.serverAddress, s.connectionError].filter { !$0.isEmpty }.joined(separator: " — "), offerLocal = IdeStore.shouldOfferRunLocally(nodeServer: s.configuredNodeServer)
                HStack(spacing: 12) {
                    Image(systemName: "bolt.horizontal.circle").font(.system(size: 18, weight: .medium)).foregroundStyle(Ink.alert)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Can’t reach Hive Server").font(inter(13.5, .semibold))
                        if !detail.isEmpty { Text(detail).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                    }
                    Spacer(minLength: 8)
                    Button { s.retryConnection() } label: { HStack(spacing: 6) { if s.reconnecting { Spinner() }; Text(offerLocal ? "Retry" : "Retry Connection") } }.buttonStyle(Pill(primary: !offerLocal)).disabled(s.reconnecting)
                    if offerLocal { Button { s.runLocally() } label: { HStack(spacing: 6) { if s.startingLocal { Spinner() }; Text("Run Locally (Zero VM)") } }.buttonStyle(Pill(primary: true)).disabled(s.startingLocal) }
                }.padding(.horizontal, 14).padding(.vertical, 10).background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.alertLine))
            }
            if s.tccNotice {
                HStack(spacing: 10) {
                    Image(systemName: "lock.shield").font(.system(size: 12.5, weight: .medium)).foregroundStyle(Ink.honey)
                    Text("macOS reset Hive’s screen/accessibility access — open Privacy Settings, remove Hive (–), re-add it (+), then click Restart Hive.").font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(3)
                    Spacer(minLength: 8)
                    Button { s.openPrivacySettings() } label: { Text("Open Privacy Settings").font(inter(12.5, .semibold)).foregroundStyle(Ink.link).underline(true, color: Ink.link.opacity(0.45)) }.buttonStyle(HandPlain()).fixedSize()
                    Button("Restart Hive") { let p = Process(); p.executableURL = URL(fileURLWithPath: "/bin/sh"); p.arguments = ["-c", "nohup /bin/sh -c 'sleep 0.5; open /Applications/Hive.app' </dev/null >/dev/null 2>&1 &"]; try? p.run(); AppDelegate.quitCompletely() }.buttonStyle(Pill()).fixedSize()
                    Button { s.dismissTcc() } label: { Image(systemName: "xmark").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Dismiss")
                }.padding(.horizontal, 12).padding(.vertical, 7).background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
        }.padding(.horizontal, 22).padding(.bottom, 8)
    }
}
// MARK: - App Entry & Lifecycle
@_silgen_name("proc_pidpath")
func hiveProcPidPath(_ pid: Int32, _ buffer: UnsafeMutableRawPointer, _ bufferSize: UInt32) -> Int32
@_silgen_name("flock")
private func hiveFlock(_ fd: Int32, _ operation: Int32) -> Int32

enum HiveInstance {
    enum Action: Equatable { case launch, focusExisting, replaceExisting }

    static let installedApp = "/Applications/Hive.app"
    static func shouldStartInBackground(arguments: [String]) -> Bool { arguments.contains("--background") || arguments.contains("--replace") }
    static func shouldSelfInstall(bundlePath: String, home: String = NSHomeDirectory()) -> Bool {
        let p = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        guard p.hasSuffix(".app"), p != installedApp else { return false }
        return p.contains("/AppTranslocation/") || ["/Volumes/", home + "/Downloads/", home + "/Desktop/"].contains(where: { p.hasPrefix($0) })
    }
    static func resolveDuplicate(replace: Bool, myBundlePath: String, myExecutablePath: String, otherExecutablePaths: [String]) -> Action {
        guard !otherExecutablePaths.isEmpty else { return .launch }
        if replace { return .replaceExisting }
        let myBundle = URL(fileURLWithPath: myBundlePath).standardizedFileURL.path, myExe = URL(fileURLWithPath: myExecutablePath).standardizedFileURL.path
        let others = otherExecutablePaths.map { $0.isEmpty ? "" : URL(fileURLWithPath: $0).standardizedFileURL.path }
        if others.allSatisfy({ $0 == myExe }) || (myBundle != installedApp && others.contains(where: { $0.hasPrefix(installedApp + "/") })) { return .focusExisting }
        return .replaceExisting
    }
    private static var instanceLockFd: Int32 = -1
    static var lockDirectory: String { (NSHomeDirectory() as NSString).appendingPathComponent(".config/hive") }
    static func openLockFile(_ path: String) -> Int32 {
        try? FileManager.default.createDirectory(atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
        return Darwin.open(path, O_CREAT | O_RDWR | O_CLOEXEC, mode_t(0o600))
    }
    static func readPid(from fd: Int32) -> Int32? {
        guard fd >= 0 else { return nil }; Darwin.lseek(fd, 0, SEEK_SET)
        var buf = [UInt8](repeating: 0, count: 64); let n = Darwin.read(fd, &buf, buf.count); guard n > 0 else { return nil }
        guard let pid = Int32(String(decoding: buf.prefix(n), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)), pid > 0 else { return nil }
        return pid
    }
    static func writePid(_ pid: Int32, to fd: Int32) {
        guard fd >= 0 else { return }; Darwin.ftruncate(fd, 0); Darwin.lseek(fd, 0, SEEK_SET)
        let bytes = Array("\(pid)\n".utf8); _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, bytes.count) }
    }
    static func tryAcquireInstanceLock(at path: String, pid: Int32 = ProcessInfo.processInfo.processIdentifier) -> (acquired: Bool, fd: Int32, holderPid: Int32?) {
        let fd = openLockFile(path); guard fd >= 0 else { return (true, -1, nil) }
        if hiveFlock(fd, LOCK_EX | LOCK_NB) == 0 { writePid(pid, to: fd); return (true, fd, nil) }
        return (false, fd, readPid(from: fd))
    }
    private static func executablePath(forPid pid: Int32) -> String {
        var buf = [CChar](repeating: 0, count: 4096); let cap = UInt32(buf.count - 1)
        let len = buf.withUnsafeMutableBytes { hiveProcPidPath(pid, $0.baseAddress!, cap) }
        return len > 0 ? String(cString: buf) : ""
    }
    private static func executablePath(for app: NSRunningApplication) -> String {
        let p = executablePath(forPid: app.processIdentifier)
        return !p.isEmpty ? p : (app.executableURL?.standardizedFileURL.path ?? app.bundleURL?.standardizedFileURL.path ?? "")
    }
    @discardableResult
    static func installToApplicationsIfNeeded() -> Bool {
        let here = Bundle.main.bundleURL.standardizedFileURL; guard shouldSelfInstall(bundlePath: here.path) else { return false }
        let dest = URL(fileURLWithPath: installedApp), staged = URL(fileURLWithPath: "/Applications/.Hive.app.staging"), fm = FileManager.default
        try? fm.removeItem(at: staged)
        let copy = Process(); copy.executableURL = URL(fileURLWithPath: "/usr/bin/ditto"); copy.arguments = ["--noqtn", here.path, staged.path]
        guard (try? copy.run()) != nil else { return false }; copy.waitUntilExit()
        guard copy.terminationStatus == 0 else { try? fm.removeItem(at: staged); return false }
        // Stop any existing installed HiveIDE BEFORE replacing /Applications/Hive.app so macOS tccd never sees ENOENT on a live process vnode.
        let me = ProcessInfo.processInfo.processIdentifier
        if let bid = Bundle.main.bundleIdentifier {
            for other in NSRunningApplication.runningApplications(withBundleIdentifier: bid) where other.processIdentifier != me && !other.isTerminated {
                if executablePath(for: other).hasPrefix(installedApp + "/") {
                    other.terminate()
                    for _ in 0..<25 where !other.isTerminated { Thread.sleep(forTimeInterval: 0.08) }
                    if !other.isTerminated { other.forceTerminate() }
                }
            }
        }
        do {
            if fm.fileExists(atPath: dest.path) { _ = try fm.replaceItemAt(dest, withItemAt: staged, backupItemName: nil, options: [.usingNewMetadataOnly]) }
            else { try fm.moveItem(at: staged, to: dest) }
        } catch { try? fm.removeItem(at: staged); return false }
        registerSafariExtension(in: dest.path)
        let open = Process(); open.executableURL = URL(fileURLWithPath: "/usr/bin/open"); open.arguments = ["-g", "-n", dest.path, "--args", "--replace", "--background"]
        guard (try? open.run()) != nil else { return false }; open.waitUntilExit(); guard open.terminationStatus == 0 else { return false }
        if here.path.hasPrefix("/Volumes/") {
            let d = Process(); d.executableURL = URL(fileURLWithPath: "/bin/sh"); d.arguments = ["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet", here.deletingLastPathComponent().path]; try? d.run()
        }
        return true
    }
    private static let safariRegisterQueue = DispatchQueue(label: "app.hive.safari-register", qos: .utility)
    private static let lsregisterPath = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    static func staleSafariExtensionPaths(pluginkitOutput: String, expectedPath: String = installedApp + "/Contents/PlugIns/Safari.appex") -> [String] {
        let want = URL(fileURLWithPath: expectedPath).standardizedFileURL.path
        var stale: [String] = [], seen: Set<String> = []
        for rawLine in pluginkitOutput.split(whereSeparator: \.isNewline) {
            let line = String(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
            let path: String
            if let tabIdx = line.lastIndex(of: "\t") {
                path = String(line[line.index(after: tabIdx)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            } else if let spRange = line.range(of: " /") {
                path = String(line[line.index(after: spRange.lowerBound)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            } else { continue }
            guard path.hasPrefix("/"), path.hasSuffix(".appex") else { continue }
            let std = URL(fileURLWithPath: path).standardizedFileURL.path
            if std != want && seen.insert(std).inserted { stale.append(std) }
        }
        return stale
    }
    private static func runQuiet(_ exe: String, _ args: [String], captureStdout: Bool = false) -> String {
        let p = Process(); p.executableURL = URL(fileURLWithPath: exe); p.arguments = args
        let pipe = captureStdout ? Pipe() : nil
        p.standardOutput = pipe ?? FileHandle.nullDevice; p.standardError = FileHandle.nullDevice
        guard (try? p.run()) != nil else { return "" }
        let out = pipe.map { String(decoding: $0.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self) } ?? ""
        p.waitUntilExit()
        return out
    }
    static func registerSafariExtension(in bundlePath: String = Bundle.main.bundleURL.standardizedFileURL.path) {
        let stdBundle = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        let appex = (stdBundle as NSString).appendingPathComponent("Contents/PlugIns/Safari.appex")
        guard stdBundle == installedApp, FileManager.default.fileExists(atPath: appex) else { return }
        safariRegisterQueue.async {
            let fm = FileManager.default, staleBundle = installedApp + ".new"
            if fm.fileExists(atPath: staleBundle) {
                let staleAppex = staleBundle + "/Contents/PlugIns/Safari.appex"
                if fm.fileExists(atPath: staleAppex) { _ = runQuiet("/usr/bin/pluginkit", ["-r", staleAppex]) }
                _ = runQuiet(lsregisterPath, ["-u", staleBundle])
                try? fm.removeItem(atPath: staleBundle)
            }
            let listed = runQuiet("/usr/bin/pluginkit", ["-m", "-v", "-i", "app.hive.mac.safari"], captureStdout: true)
            for stale in staleSafariExtensionPaths(pluginkitOutput: listed, expectedPath: appex) {
                _ = runQuiet("/usr/bin/pluginkit", ["-r", stale])
            }
            _ = runQuiet(lsregisterPath, ["-f", stdBundle])
            _ = runQuiet("/usr/bin/pluginkit", ["-a", appex])
            _ = runQuiet("/usr/bin/pluginkit", ["-e", "use", "-i", "app.hive.mac.safari"])
        }
    }
    static func enforceSingleInstance() {
        let me = ProcessInfo.processInfo.processIdentifier
        let launchFd = openLockFile((lockDirectory as NSString).appendingPathComponent("ide-launch.lock"))
        if launchFd >= 0 { _ = hiveFlock(launchFd, LOCK_EX) }
        defer { if launchFd >= 0 { Darwin.close(launchFd) } }
        let bid = Bundle.main.bundleIdentifier ?? ""
        let others = bid.isEmpty ? [] : NSRunningApplication.runningApplications(withBundleIdentifier: bid).filter { $0.processIdentifier != me && !$0.isTerminated }
        let lock = tryAcquireInstanceLock(at: (lockDirectory as NSString).appendingPathComponent("ide.lock"), pid: me)
        var acquired = lock.acquired
        let holderPid = (!acquired ? lock.holderPid : nil).flatMap { ($0 != me && Darwin.kill($0, 0) == 0) ? $0 : nil }
        if acquired && others.isEmpty { instanceLockFd = lock.fd; return }
        var otherPaths = others.map { executablePath(for: $0) }
        if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) { otherPaths.append(executablePath(forPid: hp)) }
        if otherPaths.isEmpty { otherPaths.append(Bundle.main.executablePath ?? "") }
        switch resolveDuplicate(replace: CommandLine.arguments.contains("--replace"), myBundlePath: Bundle.main.bundleURL.path, myExecutablePath: Bundle.main.executablePath ?? "", otherExecutablePaths: otherPaths) {
        case .launch:
            if acquired { instanceLockFd = lock.fd; return }
            if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0)
        case .focusExisting:
            if !shouldStartInBackground(arguments: CommandLine.arguments) {
                DistributedNotificationCenter.default().postNotificationName(.init("app.hive.mac.showWindow"), object: nil, userInfo: nil, deliverImmediately: true)
                if let target = others.first(where: { executablePath(for: $0).hasPrefix(installedApp + "/") }) ?? others.first ?? holderPid.flatMap({ NSRunningApplication(processIdentifier: $0) }), target.activationPolicy == .regular { target.activate(options: []) }
            }
            if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0)
        case .replaceExisting:
            DistributedNotificationCenter.default().postNotificationName(.init("app.hive.mac.quitForReplace"), object: "\(me)", userInfo: nil, deliverImmediately: true)
            for app in others { _ = app.terminate() }
            if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) { _ = Darwin.kill(hp, SIGTERM) }
            let deadline = Date().addingTimeInterval(2.5)
            while Date() < deadline {
                if !acquired && lock.fd >= 0 && hiveFlock(lock.fd, LOCK_EX | LOCK_NB) == 0 { acquired = true }
                if acquired && others.allSatisfy(\.isTerminated) { break }
                Thread.sleep(forTimeInterval: 0.05)
            }
            for app in others where !app.isTerminated { _ = app.forceTerminate() }
            if !acquired, let hp = holderPid { _ = Darwin.kill(hp, SIGKILL) }
            let killDeadline = Date().addingTimeInterval(1.5)
            while Date() < killDeadline {
                if !acquired && lock.fd >= 0 && hiveFlock(lock.fd, LOCK_EX | LOCK_NB) == 0 { acquired = true }
                if acquired && others.allSatisfy(\.isTerminated) { break }
                Thread.sleep(forTimeInterval: 0.05)
            }
            if acquired { writePid(me, to: lock.fd); instanceLockFd = lock.fd } else { if lock.fd >= 0 { Darwin.close(lock.fd) }; exit(0) }
        }
    }
}

private final class MainWindowKeeper: NSObject, NSWindowDelegate {
    weak var appDelegate: AppDelegate?
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if appDelegate?.allowFullQuit == true { return true }
        appDelegate?.hideToMenuBar()
        return false
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    private var daemon: Process?
    private let windowKeeper = MainWindowKeeper()
    weak var keptMainWindow: NSWindow?
    var allowFullQuit = false
    var suppressInitialWindow = HiveInstance.shouldStartInBackground(arguments: CommandLine.arguments)
    var openMainWindowAction: (() -> Void)?
    private var pendingHideToMenuBar = false
    private var exitingFullScreenWindows: Set<ObjectIdentifier> = []

    private func mainWindows(excluding: NSWindow? = nil) -> [NSWindow] {
        var list = NSApp.windows.filter { $0 != excluding && !($0 is NSPanel) && $0.canBecomeMain }
        if let kept = keptMainWindow, kept != excluding, !list.contains(kept) { list.insert(kept, at: 0) }
        return list
    }
    func attachMainWindow(_ w: NSWindow) {
        keptMainWindow = w
        windowKeeper.appDelegate = self
        if w.delegate == nil || w.delegate === windowKeeper { w.delegate = windowKeeper }
        Self.configureDesktopWindow(w)
    }
    static func targetActivationPolicy(hasVisibleMainWindow: Bool) -> NSApplication.ActivationPolicy { hasVisibleMainWindow ? .regular : .accessory }
    static func needsFullScreenExitBeforeHide(styleMask: NSWindow.StyleMask) -> Bool { styleMask.contains(.fullScreen) }
    static func activationDelay(wasAccessory: Bool) -> TimeInterval { wasAccessory ? 0.08 : 0.0 }
    private func finishHideToMenuBar() {
        guard pendingHideToMenuBar, !allowFullQuit else { return }
        pendingHideToMenuBar = false
        exitingFullScreenWindows.removeAll()
        for w in mainWindows() { w.orderOut(nil) }
        if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
    }
    func hideToMenuBar() {
        guard !allowFullQuit else { return }
        pendingHideToMenuBar = true
        let wins = mainWindows()
        var waitingFullScreen: [NSWindow] = []
        for w in wins {
            if Self.needsFullScreenExitBeforeHide(styleMask: w.styleMask) {
                exitingFullScreenWindows.insert(ObjectIdentifier(w))
                waitingFullScreen.append(w)
            } else {
                w.orderOut(nil)
            }
        }
        if waitingFullScreen.isEmpty {
            finishHideToMenuBar()
            return
        }
        // Exit macOS native fullscreen BEFORE ordering out so Mission Control never keeps a stuck black Fullscreen Space.
        for w in waitingFullScreen { w.toggleFullScreen(nil) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) { [weak self] in
            guard let self, self.pendingHideToMenuBar else { return }
            self.finishHideToMenuBar()
        }
    }
    static func desktopCollectionBehavior(from current: NSWindow.CollectionBehavior) -> NSWindow.CollectionBehavior {
        current.subtracting([.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace, .stationary, .transient]).union([.managed, .fullScreenPrimary])
    }
    static func configureDesktopWindow(_ w: NSWindow) { w.collectionBehavior = desktopCollectionBehavior(from: w.collectionBehavior); w.level = .normal }
    static func shouldReopenMainWindow(hasVisibleWindowsFlag: Bool, mainWindows: [(visible: Bool, miniaturized: Bool)]) -> Bool {
        !hasVisibleWindowsFlag || !mainWindows.contains(where: { $0.visible && !$0.miniaturized })
    }
    func showDesktopWindow() {
        suppressInitialWindow = false
        pendingHideToMenuBar = false
        exitingFullScreenWindows.removeAll()
        let wasAccessory = NSApp.activationPolicy() != .regular || NSRunningApplication.current.activationPolicy != .regular
        if NSApp.activationPolicy() != .regular { NSApp.setActivationPolicy(.regular) }
        let activate = { NSRunningApplication.current.activate(options: [.activateAllWindows]); NSApp.activate() }
        let present = { [weak self] in
            guard let self, !self.pendingHideToMenuBar else { return }
            activate()
            let wins = self.mainWindows()
            if let existing = wins.first {
                for extra in wins.dropFirst() { extra.orderOut(nil) }
                self.attachMainWindow(existing)
                existing.alphaValue = 1
                if existing.isMiniaturized { existing.deminiaturize(nil) }
                existing.makeKeyAndOrderFront(nil)
                activate()
            } else {
                self.openMainWindowAction?()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
                    guard let self, !self.pendingHideToMenuBar else { return }
                    let opened = self.mainWindows()
                    if let first = opened.first {
                        self.attachMainWindow(first); first.alphaValue = 1
                        if first.isMiniaturized { first.deminiaturize(nil) }
                        first.makeKeyAndOrderFront(nil); activate()
                    } else {
                        self.openMainWindowAction?()
                    }
                }
            }
        }
        guard wasAccessory else { DispatchQueue.main.async(execute: present); return }
        // Wait until WindowServer finishes promoting .accessory -> .regular so macOS switches to a normal Desktop Space instead of floating over another app's fullscreen Space.
        func waitRegular(_ left: Int) {
            guard !pendingHideToMenuBar else { return }
            if NSRunningApplication.current.activationPolicy == .regular || left <= 0 {
                DispatchQueue.main.asyncAfter(deadline: .now() + Self.activationDelay(wasAccessory: true), execute: present)
            } else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { waitRegular(left - 1) }
            }
        }
        DispatchQueue.main.async { waitRegular(20) }
    }
    func quitCompletely() { allowFullQuit = true; NSApp.terminate(nil) }
    func applicationWillFinishLaunching(_ notification: Notification) { NSApp.setActivationPolicy(Self.targetActivationPolicy(hasVisibleMainWindow: !suppressInitialWindow)) }
    static weak var shared: AppDelegate?
    static func quitCompletely() {
        shared?.allowFullQuit = true
        NSApp.terminate(nil)
    }
    func applicationDidFinishLaunching(_ notification: Notification) {
        Self.shared = self
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "") + "/hive"
        if FileManager.default.isExecutableFile(atPath: bin) {
            let p = Process(); p.executableURL = URL(fileURLWithPath: bin); p.arguments = ["daemon"]
            p.environment = ProcessInfo.processInfo.environment.merging(["HIVE_APP_PID": "\(ProcessInfo.processInfo.processIdentifier)"]) { _, new in new }
            try? p.run(); daemon = p
        }
        if suppressInitialWindow {
            hideToMenuBar()
            DispatchQueue.main.async { [weak self] in if self?.suppressInitialWindow == true { self?.hideToMenuBar() } }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willPowerOffNotification, object: nil, queue: .main) { [weak self] _ in self?.allowFullQuit = true }
        NotificationCenter.default.addObserver(forName: NSWindow.didExitFullScreenNotification, object: nil, queue: .main) { [weak self] note in
            guard let self, let w = note.object as? NSWindow else { return }
            let oid = ObjectIdentifier(w)
            guard self.exitingFullScreenWindows.remove(oid) != nil else { return }
            if self.pendingHideToMenuBar {
                w.orderOut(nil)
                if self.exitingFullScreenWindows.isEmpty { self.finishHideToMenuBar() }
            }
        }
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { [weak self] note in
            guard let self, let closing = note.object as? NSWindow, !(closing is NSPanel), closing.canBecomeMain else { return }
            if self.keptMainWindow === closing { self.keptMainWindow = nil }
            self.exitingFullScreenWindows.remove(ObjectIdentifier(closing))
            DispatchQueue.main.async {
                guard !self.allowFullQuit, !self.mainWindows(excluding: closing).contains(where: { $0.isVisible }) else { return }
                if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
            }
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("app.hive.mac.quitForReplace"), object: nil, queue: .main) { [weak self] note in
            if note.object as? String != "\(ProcessInfo.processInfo.processIdentifier)" { self?.quitCompletely() }
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("app.hive.mac.showWindow"), object: nil, queue: .main) { [weak self] _ in self?.showDesktopWindow() }
        Task { @MainActor in
            HiveInstance.registerSafariExtension(); IdeStore.shared.refreshTtsStatus()
            MacControlIndicator.shared.start(); AppUpdateIndicator.shared.start(); QuickBar.shared.start(); VoiceEngine.shared.recoverPendingOnLaunch(); MacWakeWordListener.shared.startIfEnabled()
        }
        if Bundle.main.bundleIdentifier != nil {
            let center = UNUserNotificationCenter.current()
            center.delegate = self
            center.requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
        }
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { ev in
            if ev.keyCode == 53 && ev.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty {
                if IdeStore.shared.ttsSpeaking && !VoiceEngine.shared.isActive {
                    IdeStore.shared.stopReadAloud()
                    return nil
                }
            }
            return ev
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply { if allowFullQuit { return .terminateNow }; hideToMenuBar(); return .terminateCancel }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        let states = mainWindows().map { (visible: $0.isVisible, miniaturized: $0.isMiniaturized) }
        if Self.shouldReopenMainWindow(hasVisibleWindowsFlag: flag, mainWindows: states) { showDesktopWindow() }
        return true
    }
    func application(_ application: NSApplication, open urls: [URL]) {
        guard let url = urls.first, url.scheme?.lowercased() == "hive" else { return }
        showDesktopWindow()
        let host = (url.host ?? "").lowercased(), segs = url.pathComponents.filter { $0 != "/" }
        Task { @MainActor in
            if host == "task", let tid = segs.first.flatMap(Int.init), tid > 0 {
                let lid = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "log" }?.value.flatMap(Int.init) ?? 0
                IdeStore.shared.open(task: tid, focusLogId: lid)
                if lid == 0 { IdeStore.shared.dashboard = !["activity", "logs"].contains(segs.dropFirst().first?.lowercased() ?? "") }
            } else if host == "tasks" || host == "agents" { IdeStore.shared.show(.agents) }
            else if host == "workspace", let cur = IdeStore.shared.sessions.first?.focus.id { IdeStore.shared.open(task: cur); IdeStore.shared.dashboard = true }
        }
    }
    func applicationWillTerminate(_ notification: Notification) { IdeStore.shared.flushAllDraftsSynchronously(); IdeStore.shared.applyStagedUpdateOnQuitIfPending(); VoiceEngine.shared.shutdown() }
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler completionHandler: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo
        let tid = (info["task_id"] as? NSNumber)?.intValue ?? (info["task_id"] as? Int) ?? 0
        let subId = (info["subagent_id"] as? String) ?? ""
        showDesktopWindow()
        Task { @MainActor in
            IdeStore.shared.openFromNotification(taskId: tid, subagentId: subId)
        }
        completionHandler()
    }
}

@main
enum HiveEntry {
    static func main() {
        if CommandLine.arguments.count >= 3 && CommandLine.arguments[1] == "apple" { runAppleEventKit(CommandLine.arguments[2]); exit(0) }
        if HiveInstance.installToApplicationsIfNeeded() { exit(0) }
        HiveInstance.enforceSingleInstance()
        if let fontsDir = Bundle.main.resourceURL?.appendingPathComponent("Fonts"),
           let urls = try? FileManager.default.contentsOfDirectory(at: fontsDir, includingPropertiesForKeys: nil) {
            for u in urls where u.pathExtension.lowercased() == "ttf" || u.pathExtension.lowercased() == "otf" {
                CTFontManagerRegisterFontsForURL(u as CFURL, .process, nil)
            }
        }
        if let urls = Bundle.main.urls(forResourcesWithExtension: "ttf", subdirectory: nil) {
            for u in urls { CTFontManagerRegisterFontsForURL(u as CFURL, .process, nil) }
        }
        HiveIDEApp.main()
    }
}

private struct QuietWindowSuppressor: NSViewRepresentable {
    let delegate: AppDelegate
    final class Probe: NSView {
        weak var delegate: AppDelegate?
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            super.viewWillMove(toWindow: newWindow)
            guard let w = newWindow else { return }
            delegate?.attachMainWindow(w)
            guard let d = delegate, d.suppressInitialWindow else { return }
            w.alphaValue = 0
            DispatchQueue.main.async {
                guard d.suppressInitialWindow else { w.alphaValue = 1; return }
                w.orderOut(nil)
                w.alphaValue = 1
            }
        }
    }
    func makeNSView(context: Context) -> Probe { let v = Probe(); v.delegate = delegate; return v }
    func updateNSView(_ v: Probe, context: Context) { v.delegate = delegate }
}

struct HiveIDEApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @Environment(\.openWindow) private var openWindow
    // Hive's own icon in the menu bar, at menu-bar size.
    static let menuIcon: NSImage = {
        let icon = NSApp.applicationIconImage ?? NSImage()
        return NSImage(size: NSSize(width: 18, height: 18), flipped: false) { rect in
            NSBezierPath(roundedRect: rect, xRadius: 4.5, yRadius: 4.5).addClip(); icon.draw(in: rect); return true
        }
    }()
    var body: some Scene {
        Window("Hive", id: "main") {
            ContentView(s: IdeStore.shared)
                .frame(minWidth: 900, minHeight: 600)
                .background(QuietWindowSuppressor(delegate: delegate))
                .onAppear {
                    delegate.openMainWindowAction = { openWindow(id: "main") }
                    if delegate.suppressInitialWindow {
                        delegate.hideToMenuBar()
                    }
                }
        }
            .defaultSize(width: 1240, height: 800).windowStyle(.hiddenTitleBar)
            .commands {
                CommandGroup(replacing: .appSettings) {
                    Button("Settings…") { IdeStore.shared.show(.devices) }.keyboardShortcut(",", modifiers: .command)
                }
                CommandGroup(replacing: .appTermination) {
                    Button("Close to Menu Bar") { delegate.hideToMenuBar() }.keyboardShortcut("q")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Session") { IdeStore.shared.show(.agents); NotificationCenter.default.post(name: .init("hive.focusComposer"), object: nil) }.keyboardShortcut("n")
                }
                CommandGroup(after: .toolbar) {
                    Button("Hive") { IdeStore.shared.show(.agents) }.keyboardShortcut("1")
                    Button("Knowledge Base") { IdeStore.shared.show(.knowledge) }.keyboardShortcut("2")
                    Button("Add-ons") { IdeStore.shared.show(.apps) }.keyboardShortcut("3")
                    Button("Settings") { IdeStore.shared.show(.devices) }.keyboardShortcut("4")
                    Button("Terminal") { _ = IdeStore.shared.openBuiltInTab(kind: .terminal) }.keyboardShortcut("j")
                    Divider()
                    Button("Toggle Right Panel") { NotificationCenter.default.post(name: .init("hive.toggleRightPanel"), object: nil) }
                        .keyboardShortcut("b", modifiers: [.command, .option])
                }
            }
        MenuBarExtra {
            Button("Dictate Everywhere (fn)") { VoiceEngine.shared.toggle(.dictate) }
            if !VoiceEngine.shared.lastTranscript.isEmpty {
                Button("Copy Last Dictation") { VoiceEngine.shared.copyManually(VoiceEngine.shared.lastTranscript) }
            }
            Button("Quick Bar (fn+Shift)") { QuickBar.shared.toggle() }
            Button("Open Hive") {
                delegate.openMainWindowAction = { openWindow(id: "main") }
                delegate.showDesktopWindow()
                IdeStore.shared.show(.agents)
            }
            Divider()
            Button("Quit Hive Completely") { delegate.quitCompletely() }
        } label: {
            Image(nsImage: Self.menuIcon)
                .onAppear { delegate.openMainWindowAction = { openWindow(id: "main") } }
        }
    }
}
