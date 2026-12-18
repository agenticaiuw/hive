import AppKit
import Darwin
import EventKit
import Foundation
import SwiftUI
// MARK: - EventKit Helper (`HiveIDE apple <json>`)

// Picks an explicit calendar, or a dedicated "Hive" calendar (creating it once) so Hive never dumps blocks into specialized calendars like "Exam".
func hiveEventCalendar(in store: EKEventStore, preferred: String = "") -> EKCalendar? {
    let all = store.calendars(for: .event).filter(\.allowsContentModifications)
    let want = preferred.trimmingCharacters(in: .whitespacesAndNewlines)
    if !want.isEmpty, let hit = all.first(where: { $0.title.caseInsensitiveCompare(want) == .orderedSame }) { return hit }
    if let hive = all.first(where: { $0.title.caseInsensitiveCompare("Hive") == .orderedSame }) { return hive }
    if let src = store.defaultCalendarForNewEvents?.source ?? store.sources.first(where: { $0.sourceType == .calDAV || $0.sourceType == .local }) {
        let c = EKCalendar(for: .event, eventStore: store)
        c.title = "Hive"; c.source = src
        if (try? store.saveCalendar(c, commit: true)) != nil { return c }
    }
    return store.defaultCalendarForNewEvents
}

func runAppleEventKit(_ raw: String) {
    let req = (try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]) ?? [:]
    let act = (req["action"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let store = EKEventStore(), iso = ISO8601DateFormatter(), isoF = ISO8601DateFormatter()
    isoF.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    func emit(_ o: [String: Any]) { if let d = try? JSONSerialization.data(withJSONObject: o) { print(String(decoding: d, as: UTF8.self)) } }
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
            guard !s("title").isEmpty, let c = cal(.reminder, "list") ?? store.defaultCalendarForNewReminders() else { emit(["error": "Missing title or list."]); return }
            let r = EKReminder(eventStore: store); r.title = s("title"); r.calendar = c
            if let n = req["notes"] as? String { r.notes = n }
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
            let e = EKEvent(eventStore: store); e.title = s("title"); e.startDate = st; e.endDate = en; e.isAllDay = (req["all_day"] as? Bool) ?? false; e.calendar = c
            if let l = req["location"] as? String { e.location = l }
            if let n = req["notes"] as? String { e.notes = n }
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
        VStack(spacing: 0) {
            TopBar(s: s)
            Hair()
            if !s.serverOnline || s.tccNotice { ConnectionBanner(s: s) }
            switch s.page {
            case .chat:
                Workspace(s: s)
            case .agents: AgentsPage(s: s)
            case .rules: RulesPage(s: s).id(s.searchResult)
            case .knowledge: KnowledgePage(s: s).id(s.searchResult)
            case .apps: AppsPage(s: s)
            case .devices, .accounts: DevicesPage(s: s)
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity).background(Ink.bg)
        .disabled(s.searching)
        .overlay {
            if s.searching {
                Color.black.opacity(0.45).onTapGesture { s.searching = false }
                WorkspaceSearch(s: s)
            }
        }
        .foregroundStyle(Ink.text).font(inter(14)).tint(Ink.honey).preferredColorScheme(.dark).ignoresSafeArea()
    }
}

struct WorkspaceSearch: View {
    @ObservedObject var s: IdeStore
    @State private var query = ""
    @FocusState private var focused: Bool
    private func matches(_ text: String) -> Bool { query.isEmpty || text.localizedCaseInsensitiveContains(query) }
    private func hit(_ label: String, _ text: String, action: @escaping () -> Void) -> some View {
        Button { s.searching = false; action() } label: {
            HStack { Tag(text: label); Text(text).lineLimit(2).multilineTextAlignment(.leading); Spacer() }
                .padding(8).contentShape(Rectangle())
        }.buttonStyle(HandPlain())
    }
    var body: some View {
        let sessions = s.sessions
        VStack(spacing: 8) {
            HStack {
                Image(systemName: "magnifyingglass")
                TextField("Search sessions, tasks, rules and data", text: $query).textFieldStyle(.plain).focused($focused)
                IconButton(icon: "xmark", help: "Close") { s.searching = false }
            }.padding(.horizontal, 8)
            Hair()
            ScrollView {
                LazyVStack(alignment: .leading) {
                    ForEach(sessions.filter { matches("\($0.title) \($0.focus.title) \($0.focus.agentName) \($0.focus.project) \($0.focus.sourceLabel)") }) { g in
                        hit("Session", g.title) { s.open(task: g.focus.id) }
                    }
                    if !query.isEmpty {
                        ForEach(s.allTasks.filter { matches("#\($0.id) \($0.title) \($0.quote) \($0.outcome)") }) { t in
                            hit("#\(t.id)", t.title) { s.open(task: t.id) }
                        }
                        ForEach(s.rules.filter { matches("R\($0.id) \($0.text) \($0.scope) \($0.codeRefs.map(\.label).joined(separator: " "))") }) { r in
                            hit("R\(r.id)", r.text) { s.show(.rules, result: "r\(r.id)") }
                        }
                        ForEach(s.facts.filter { matches("\($0.key) \($0.value)") }) { f in
                            hit(f.section, "\(f.key) · \(f.value)") { s.show(.knowledge, result: f.domain) }
                        }
                        ForEach(s.objects.filter { matches("\($0.kind) \($0.title) \($0.summary)") }) { o in
                            hit(o.kind, "\(o.title) · \(o.summary)") { s.show(.knowledge, result: "obj:\(o.kind)") }
                        }
                    }
                }
            }
        }.padding(14).frame(width: 590, height: 420).background(Ink.card, in: RoundedRectangle(cornerRadius: 20))
        .overlay(RoundedRectangle(cornerRadius: 20).strokeBorder(Ink.strong)).shadow(radius: 30)
        .onAppear { focused = true; s.refreshState() }.onExitCommand { s.searching = false }
    }
}
struct TopBar: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        let chat = s.page == .chat, t = chat ? s.task : nil
        HStack(spacing: 6) {
            Logo(size: 20).padding(.trailing, 4)
            if chat && (s.selectedChat != nil || s.inFolder || s.direct) {
                Button("← Agents") { s.show(.agents) }.buttonStyle(HandPlain()).foregroundStyle(Ink.muted)
                Text(t?.displayTitle ?? (s.inFolder ? s.folderTitle : s.direct ? "New agent" : "Objective #\(s.selectedChat ?? 0)")).font(inter(14, .semibold)).lineLimit(1)
                if let t { TaskStatus(t: t); Tag(text: t.harness).fixedSize() }
            } else {
                let needsCnt = s.approvals.count + s.sessions.filter { $0.focus.status == "needs" }.count
                let activeCnt = needsCnt + s.sessions.filter { !$0.focus.isBackgroundService && $0.focus.status == "working" }.count
                tabButton("Agents", on: s.page == .agents, count: activeCnt, urgent: needsCnt > 0) { s.show(.agents) }
                tabButton("Rules", on: s.page == .rules) { s.show(.rules) }
                tabButton("Knowledge Base", on: s.page == .knowledge) { s.show(.knowledge) }
                tabButton("Add-ons", on: s.page == .apps) { s.show(.apps) }
                tabButton("Settings", on: s.page == .devices || s.page == .accounts) { s.show(.devices) }
            }
            Spacer(minLength: 8)
            if !s.statusNote.isEmpty { Text(s.statusNote).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(1) }
            if let t, !s.inFolder {
                let q = s.catchupQueue
                let idx = q.firstIndex { $0.id == t.id || (t.agentId > 0 && $0.agentId == t.agentId) }
                let prevId = idx.flatMap { $0 > 0 ? q[$0 - 1].id : nil }
                let nextId = idx.flatMap { $0 + 1 < q.count ? q[$0 + 1].id : nil } ?? q.first(where: { $0.id != t.id && (t.agentId == 0 || $0.agentId != t.agentId) })?.id
                if t.status == "working" || t.status == "open" {
                    Button { s.pauseTask(t.id) } label: { HStack(spacing: 5) { Image(systemName: "pause.fill").font(.system(size: 10)); Text("Pause") }.frame(minWidth: 64) }
                        .buttonStyle(Pill()).fixedSize().help("Pause this agent (keep its progress to resume later)")
                } else if t.status == "idle" {
                    Button { s.resumeTask(t.id) } label: { HStack(spacing: 5) { Image(systemName: "play.fill").font(.system(size: 10)); Text("Resume") }.frame(minWidth: 64) }
                        .buttonStyle(Pill()).fixedSize().help("Resume this paused agent")
                }
                if q.count > 1 {
                    HStack(spacing: 2) {
                        Button { if let p = prevId { s.open(task: p) } } label: { Image(systemName: "chevron.left").font(.system(size: 10.5, weight: .semibold)).frame(width: 22, height: 22) }
                            .buttonStyle(HandPlain()).disabled(prevId == nil).foregroundStyle(prevId == nil ? Ink.faint : Ink.muted)
                        Text("\((idx ?? 0) + 1)/\(q.count)").font(inter(11.5, .medium).monospacedDigit()).foregroundStyle(Ink.faint).frame(minWidth: 26)
                        Button { if let n = nextId { s.open(task: n) } } label: { Image(systemName: "chevron.right").font(.system(size: 10.5, weight: .semibold)).frame(width: 22, height: 22) }
                            .buttonStyle(HandPlain()).disabled(nextId == nil).foregroundStyle(nextId == nil ? Ink.faint : Ink.muted)
                    }.padding(.horizontal, 4).padding(.vertical, 2).background(Ink.card, in: Capsule()).overlay(Capsule().strokeBorder(Ink.line)).fixedSize()
                }
                if t.status == "needs" {
                    Button("Retire") { s.retireTask(t.id, title: t.displayTitle) }.buttonStyle(Pill()).fixedSize().help("Retire this agent and remove from Needs You")
                    if let nextId { Button("Next ›") { s.open(task: nextId) }.buttonStyle(Pill(primary: true)).fixedSize().help("Skip to the next session") }
                } else if idx != nil || (t.status == "done" && !s.isDoneReviewed(t)) {
                    let cta = t.status == "done" ? (nextId != nil ? "Reviewed & Next ✓" : "Reviewed ✓") : (nextId != nil ? "Caught up & Next ✓" : "Caught up ✓")
                    Button { s.markCaughtUp(t, advance: true) } label: { Text(cta).frame(minWidth: 126) }
                        .buttonStyle(Pill(primary: true)).fixedSize().help("Mark caught up and move to the next session")
                }
                let taskCnt = s.sessions.first { $0.id == t.groupKey }?.tasks.count ?? 1
                HStack(spacing: 2) {
                    tabButton("Workspace", on: s.sessionTab == .workspace) { s.sessionTab = .workspace }
                    tabButton("Tasks", on: s.sessionTab == .tasks, count: taskCnt) { s.sessionTab = .tasks }
                    tabButton("Activity", on: s.sessionTab == .activity) { s.sessionTab = .activity; if s.log.isEmpty { s.refreshChat() } }
                }.padding(3).background(Ink.card, in: Capsule()).fixedSize()
            }
            if s.inFolder {
                Button { s.auditPlan == nil ? s.loadAuditPlan() : s.dismissAuditPlan() } label: {
                    HStack(spacing: 5) { if s.loadingAuditPlan { Spinner() }; Text(s.loadingAuditPlan ? "Scanning…" : (s.auditPlan == nil ? "Audit codebase" : "Hide audit")) }
                }.buttonStyle(Pill()).disabled(s.loadingAuditPlan).help("Scan this project and build an interactive audit plan")
            }
            if t != nil || s.inFolder {
                Menu {
                    if let t, t.status == "needs" || IdeStore.active.contains(t.status) { Button("Retire") { s.retireTask(t.id, title: t.displayTitle) } }
                    if s.inFolder {
                        Button("Terminal") { s.showTerm.toggle() }
                        if s.vmConnected { Button("Transfer workspace to VM") { s.transferWorkspaceToVm() } }
                    }
                    if let path = s.projects.first(where: { $0.slug == t?.project && !$0.path.isEmpty })?.path { Button("Open Folder") { NSWorkspace.shared.open(URL(fileURLWithPath: path)) } }
                } label: { Image(systemName: "ellipsis").frame(width: 24, height: 28) }
                .menuIndicator(.hidden).menuStyle(.borderlessButton).fixedSize().handCursor().help("Session actions")
            }
            Button { s.searching = true } label: { Label("⌘K", systemImage: "magnifyingglass") }
                .buttonStyle(Pill()).keyboardShortcut("k").help("Search")
        }.padding(.leading, 76).padding(.trailing, 16).frame(height: 54).lineLimit(1)
    }
}

// What stands between you and Hive: the server can't be reached (retry, or run it right here), or macOS reset Hive's permissions.
struct ConnectionBanner: View {
    @ObservedObject var s: IdeStore
    var body: some View {
        VStack(spacing: 8) {
            if !s.serverOnline {
                let detail = [s.serverAddress, s.connectionError].filter { !$0.isEmpty }.joined(separator: " · ")
                HStack(spacing: 12) {
                    Image(systemName: "bolt.horizontal.circle").font(.system(size: 18, weight: .medium)).foregroundStyle(Ink.alert)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Can’t reach Hive Server").font(inter(13.5, .semibold))
                        if !detail.isEmpty { Text(detail).font(inter(12)).foregroundStyle(Ink.muted).lineLimit(2).textSelection(.enabled) }
                    }
                    Spacer(minLength: 8)
                    Button("Retry") { s.refreshAll() }.buttonStyle(Pill())
                    Button { s.runLocally() } label: { HStack(spacing: 6) { if s.startingLocal { Spinner() }; Text("Run Locally (Zero VM)") } }
                        .buttonStyle(Pill(primary: true)).disabled(s.startingLocal)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(Ink.alertBg, in: RoundedRectangle(cornerRadius: 14)).overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Ink.alertLine))
            }
            if s.tccNotice {
                HStack(spacing: 10) {
                    Image(systemName: "lock.shield").font(.system(size: 12.5, weight: .medium)).foregroundStyle(Ink.honey)
                    Text("macOS reset Hive’s screen/accessibility access — re-add Hive in Privacy Settings.").font(inter(12.5)).foregroundStyle(Ink.muted).lineLimit(2)
                        .help("In Privacy & Security → Accessibility and Screen Recording, select Hive, click “–”, then “+” to add it again.")
                    Spacer(minLength: 8)
                    Button { s.openPrivacySettings() } label: { Text("Open Privacy Settings").font(inter(12.5, .semibold)).foregroundStyle(Ink.link).underline(true, color: Ink.link.opacity(0.45)) }.buttonStyle(HandPlain()).fixedSize()
                    Button { s.dismissTcc() } label: { Image(systemName: "xmark").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Ink.faint).contentShape(Rectangle()) }.buttonStyle(HandPlain()).help("Dismiss")
                }
                .padding(.horizontal, 12).padding(.vertical, 7)
                .background(Ink.card, in: RoundedRectangle(cornerRadius: 10)).overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(Ink.line))
            }
        }.padding(.horizontal, 22).padding(.bottom, 8)
    }
}
// MARK: - App Entry & Lifecycle
@_silgen_name("proc_pidpath")
private func hiveProcPidPath(_ pid: Int32, _ buffer: UnsafeMutableRawPointer, _ bufferSize: UInt32) -> Int32
@_silgen_name("flock")
private func hiveFlock(_ fd: Int32, _ operation: Int32) -> Int32

enum HiveInstance {
    enum Action: Equatable { case launch, focusExisting, replaceExisting }

    static let installedApp = "/Applications/Hive.app"

    static func shouldStartInBackground(arguments: [String]) -> Bool {
        arguments.contains("--background") || arguments.contains("--replace")
    }

    static func shouldSelfInstall(bundlePath: String, home: String = NSHomeDirectory()) -> Bool {
        let p = URL(fileURLWithPath: bundlePath).standardizedFileURL.path
        guard p.hasSuffix(".app"), p != installedApp else { return false }
        let prefixes = ["/Volumes/", home + "/Downloads/", home + "/Desktop/"]
        return p.contains("/AppTranslocation/") || prefixes.contains(where: { p.hasPrefix($0) })
    }

    static func resolveDuplicate(
        replace: Bool,
        myBundlePath: String,
        myExecutablePath: String,
        otherExecutablePaths: [String]
    ) -> Action {
        guard !otherExecutablePaths.isEmpty else { return .launch }
        if replace { return .replaceExisting }
        let myBundle = URL(fileURLWithPath: myBundlePath).standardizedFileURL.path
        let myExe = URL(fileURLWithPath: myExecutablePath).standardizedFileURL.path
        let others = otherExecutablePaths.map { $0.isEmpty ? "" : URL(fileURLWithPath: $0).standardizedFileURL.path }
        if others.allSatisfy({ $0 == myExe }) { return .focusExisting }
        if myBundle != installedApp && others.contains(where: { $0.hasPrefix(installedApp + "/") }) {
            return .focusExisting
        }
        return .replaceExisting
    }

    private static var instanceLockFd: Int32 = -1

    static var lockDirectory: String {
        (NSHomeDirectory() as NSString).appendingPathComponent(".config/hive")
    }

    static func openLockFile(_ path: String) -> Int32 {
        let dir = (path as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        return Darwin.open(path, O_CREAT | O_RDWR | O_CLOEXEC, mode_t(0o600))
    }

    static func readPid(from fd: Int32) -> Int32? {
        guard fd >= 0 else { return nil }
        Darwin.lseek(fd, 0, SEEK_SET)
        var buf = [UInt8](repeating: 0, count: 64)
        let n = Darwin.read(fd, &buf, buf.count)
        guard n > 0 else { return nil }
        let s = String(decoding: buf.prefix(n), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard let pid = Int32(s), pid > 0 else { return nil }
        return pid
    }

    static func writePid(_ pid: Int32, to fd: Int32) {
        guard fd >= 0 else { return }
        Darwin.ftruncate(fd, 0)
        Darwin.lseek(fd, 0, SEEK_SET)
        let bytes = Array("\(pid)\n".utf8)
        _ = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, bytes.count) }
    }

    static func tryAcquireInstanceLock(at path: String, pid: Int32 = ProcessInfo.processInfo.processIdentifier) -> (acquired: Bool, fd: Int32, holderPid: Int32?) {
        let fd = openLockFile(path)
        guard fd >= 0 else { return (true, -1, nil) }
        if hiveFlock(fd, LOCK_EX | LOCK_NB) == 0 {
            writePid(pid, to: fd)
            return (true, fd, nil)
        }
        return (false, fd, readPid(from: fd))
    }

    private static func executablePath(forPid pid: Int32) -> String {
        var buf = [CChar](repeating: 0, count: 4096)
        let capacity = UInt32(buf.count - 1)
        let len = buf.withUnsafeMutableBytes { hiveProcPidPath(pid, $0.baseAddress!, capacity) }
        return len > 0 ? String(cString: buf) : ""
    }

    private static func executablePath(for app: NSRunningApplication) -> String {
        let p = executablePath(forPid: app.processIdentifier)
        if !p.isEmpty { return p }
        return app.executableURL?.standardizedFileURL.path ?? app.bundleURL?.standardizedFileURL.path ?? ""
    }

    @discardableResult
    static func installToApplicationsIfNeeded() -> Bool {
        let here = Bundle.main.bundleURL.standardizedFileURL
        guard shouldSelfInstall(bundlePath: here.path) else { return false }
        let dest = URL(fileURLWithPath: installedApp)
        let staged = URL(fileURLWithPath: "/Applications/.Hive.app.staging")
        let fm = FileManager.default
        try? fm.removeItem(at: staged)
        let copy = Process()
        copy.executableURL = URL(fileURLWithPath: "/usr/bin/ditto")
        copy.arguments = ["--noqtn", here.path, staged.path]
        guard (try? copy.run()) != nil else { return false }
        copy.waitUntilExit()
        guard copy.terminationStatus == 0 else { try? fm.removeItem(at: staged); return false }
        do {
            if fm.fileExists(atPath: dest.path) {
                _ = try fm.replaceItemAt(dest, withItemAt: staged, backupItemName: nil, options: [.usingNewMetadataOnly])
            } else {
                try fm.moveItem(at: staged, to: dest)
            }
        } catch {
            try? fm.removeItem(at: staged)
            return false
        }
        registerSafariExtension(in: dest.path)
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        open.arguments = ["-g", "-n", dest.path, "--args", "--replace", "--background"]
        guard (try? open.run()) != nil else { return false }
        open.waitUntilExit()
        guard open.terminationStatus == 0 else { return false }
        if here.path.hasPrefix("/Volumes/") {
            let vol = here.deletingLastPathComponent().path
            let detach = Process()
            detach.executableURL = URL(fileURLWithPath: "/bin/sh")
            detach.arguments = ["-c", "sleep 3; /usr/bin/hdiutil detach \"$0\" -quiet", vol]
            try? detach.run()
        }
        return true
    }

    static func registerSafariExtension(in bundlePath: String = Bundle.main.bundleURL.standardizedFileURL.path) {
        let appex = (bundlePath as NSString).appendingPathComponent("Contents/PlugIns/Safari.appex")
        guard bundlePath == installedApp, FileManager.default.fileExists(atPath: appex) else { return }
        DispatchQueue.global(qos: .utility).async {
            let add = Process(); add.executableURL = URL(fileURLWithPath: "/usr/bin/pluginkit"); add.arguments = ["-a", appex]
            add.standardOutput = FileHandle.nullDevice; add.standardError = FileHandle.nullDevice
            try? add.run(); add.waitUntilExit()
        }
    }

    static func enforceSingleInstance() {
        let me = ProcessInfo.processInfo.processIdentifier
        let launchLockPath = (lockDirectory as NSString).appendingPathComponent("ide-launch.lock")
        let lockPath = (lockDirectory as NSString).appendingPathComponent("ide.lock")
        // Serialize concurrent launches (e.g. updater relaunch + mac-install) so two processes can never race past each other.
        let launchFd = openLockFile(launchLockPath)
        if launchFd >= 0 { _ = hiveFlock(launchFd, LOCK_EX) }
        defer { if launchFd >= 0 { Darwin.close(launchFd) } }

        let bid = Bundle.main.bundleIdentifier ?? ""
        let others = bid.isEmpty ? [] : NSRunningApplication.runningApplications(withBundleIdentifier: bid)
            .filter { $0.processIdentifier != me && !$0.isTerminated }
        let lock = tryAcquireInstanceLock(at: lockPath, pid: me)
        var acquired = lock.acquired
        let holderPid = (!acquired ? lock.holderPid : nil).flatMap { ($0 != me && Darwin.kill($0, 0) == 0) ? $0 : nil }

        if acquired && others.isEmpty {
            instanceLockFd = lock.fd
            return
        }

        var otherPaths = others.map { executablePath(for: $0) }
        if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) {
            otherPaths.append(executablePath(forPid: hp))
        }
        if otherPaths.isEmpty { otherPaths.append(Bundle.main.executablePath ?? "") }

        let action = resolveDuplicate(
            replace: CommandLine.arguments.contains("--replace"),
            myBundlePath: Bundle.main.bundleURL.path,
            myExecutablePath: Bundle.main.executablePath ?? "",
            otherExecutablePaths: otherPaths
        )
        switch action {
        case .launch:
            if acquired {
                instanceLockFd = lock.fd
                return
            }
            if lock.fd >= 0 { Darwin.close(lock.fd) }
            exit(0)
        case .focusExisting:
            if !shouldStartInBackground(arguments: CommandLine.arguments) {
                DistributedNotificationCenter.default().postNotificationName(.init("com.agenticaiuw.hive.showWindow"), object: nil, userInfo: nil, deliverImmediately: true)
                let preferred = others.first(where: { executablePath(for: $0).hasPrefix(installedApp + "/") })
                    ?? others.first
                    ?? holderPid.flatMap { NSRunningApplication(processIdentifier: $0) }
                preferred?.activate(options: [])
            }
            if lock.fd >= 0 { Darwin.close(lock.fd) }
            exit(0)
        case .replaceExisting:
            DistributedNotificationCenter.default().postNotificationName(.init("com.agenticaiuw.hive.quitForReplace"), object: "\(me)", userInfo: nil, deliverImmediately: true)
            for app in others { _ = app.terminate() }
            if let hp = holderPid, !others.contains(where: { $0.processIdentifier == hp }) {
                _ = Darwin.kill(hp, SIGTERM)
            }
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
            if acquired {
                writePid(me, to: lock.fd)
                instanceLockFd = lock.fd
            } else {
                if lock.fd >= 0 { Darwin.close(lock.fd) }
                exit(0)
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var daemon: Process?
    var allowFullQuit = false
    var suppressInitialWindow = HiveInstance.shouldStartInBackground(arguments: CommandLine.arguments)
    var openMainWindowAction: (() -> Void)?

    private func mainWindows(excluding: NSWindow? = nil) -> [NSWindow] {
        NSApp.windows.filter { $0 != excluding && !($0 is NSPanel) && $0.canBecomeMain }
    }

    func hideToMenuBar() {
        for w in mainWindows() { w.close() }
    }

    static func desktopCollectionBehavior(from current: NSWindow.CollectionBehavior) -> NSWindow.CollectionBehavior {
        current.subtracting([.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace, .stationary, .transient]).union([.managed, .fullScreenPrimary])
    }
    static func configureDesktopWindow(_ w: NSWindow) { w.collectionBehavior = desktopCollectionBehavior(from: w.collectionBehavior); w.level = .normal }

    func showDesktopWindow() {
        suppressInitialWindow = false
        let activate = { NSRunningApplication.current.activate(options: [.activateAllWindows, .activateIgnoringOtherApps]); NSApp.activate(ignoringOtherApps: true) }
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let wins = self.mainWindows()
            if let existing = wins.first {
                for extra in wins.dropFirst() { extra.close() }
                Self.configureDesktopWindow(existing); activate(); existing.makeKeyAndOrderFront(nil)
            } else {
                for w in NSApp.windows where !(w is NSPanel) && w.canBecomeMain { Self.configureDesktopWindow(w) }
                self.openMainWindowAction?()
                DispatchQueue.main.async { for w in self.mainWindows() { Self.configureDesktopWindow(w); w.makeKeyAndOrderFront(nil) }; activate() }
            }
        }
    }

    func quitCompletely() {
        allowFullQuit = true
        NSApp.terminate(nil)
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "") + "/hive"
        if FileManager.default.isExecutableFile(atPath: bin) {
            let p = Process()
            p.executableURL = URL(fileURLWithPath: bin)
            p.arguments = ["daemon"]
            p.environment = ProcessInfo.processInfo.environment.merging(["HIVE_APP_PID": "\(ProcessInfo.processInfo.processIdentifier)"]) { _, new in new }
            try? p.run()
            daemon = p
        }
        if suppressInitialWindow {
            hideToMenuBar()
            DispatchQueue.main.async { [weak self] in
                guard let self, self.suppressInitialWindow else { return }
                self.hideToMenuBar()
            }
        }
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willPowerOffNotification, object: nil, queue: .main) { [weak self] _ in
            self?.allowFullQuit = true
        }
        for (ev, tag) in [(NSWorkspace.didWakeNotification, "wake"), (NSWorkspace.willSleepNotification, "sleep"), (NSWorkspace.screensDidWakeNotification, "screen_wake"), (NSWorkspace.screensDidSleepNotification, "screen_sleep")] {
            NSWorkspace.shared.notificationCenter.addObserver(forName: ev, object: nil, queue: .main) { _ in
                Task { @MainActor in IdeStore.shared.recordLifePulse(tag); if tag == "wake" { IdeStore.shared.syncAppleCalendarOverlay() } }
            }
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("com.agenticaiuw.hive.quitForReplace"), object: nil, queue: .main) { [weak self] note in
            if let sender = note.object as? String, sender == "\(ProcessInfo.processInfo.processIdentifier)" { return }
            self?.quitCompletely()
        }
        DistributedNotificationCenter.default().addObserver(forName: .init("com.agenticaiuw.hive.showWindow"), object: nil, queue: .main) { [weak self] _ in
            self?.showDesktopWindow()
        }
        Task { @MainActor in
            HiveInstance.registerSafariExtension()
            IdeStore.shared.loadNotesCache()
            IdeStore.shared.recordLifePulse("app_start")
            IdeStore.shared.syncAppleCalendarOverlay()
            MacControlIndicator.shared.start(); AppUpdateIndicator.shared.start(); QuickBar.shared.start(); VoiceEngine.shared.warmup()
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if allowFullQuit { return .terminateNow }
        hideToMenuBar()
        return .terminateCancel
    }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { showDesktopWindow() }
        return true
    }
    func application(_ application: NSApplication, open urls: [URL]) {
        guard let url = urls.first, url.scheme?.lowercased() == "hive" else { return }
        showDesktopWindow()
        let host = (url.host ?? "").lowercased()
        let segs = url.pathComponents.filter { $0 != "/" }
        Task { @MainActor in
            if host == "task", let tid = segs.first.flatMap(Int.init), tid > 0 {
                let lid = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "log" }?.value.flatMap(Int.init) ?? 0
                IdeStore.shared.open(task: tid, focusLogId: lid)
                if lid == 0 { IdeStore.shared.dashboard = segs.dropFirst().first?.lowercased() != "activity" }
            } else if host == "tasks" || host == "agents" {
                IdeStore.shared.show(.agents)
            } else if host == "workspace", let cur = IdeStore.shared.sessions.first?.focus.id {
                IdeStore.shared.open(task: cur); IdeStore.shared.dashboard = true
            }
        }
    }
    func applicationWillTerminate(_ notification: Notification) { VoiceEngine.shared.shutdown() }
}

@main
enum HiveEntry {
    static func main() {
        if CommandLine.arguments.count >= 3 && CommandLine.arguments[1] == "apple" { runAppleEventKit(CommandLine.arguments[2]); exit(0) }
        if HiveInstance.installToApplicationsIfNeeded() { exit(0) }
        HiveInstance.enforceSingleInstance()
        if let font = Bundle.main.url(forResource: "inter", withExtension: "woff2") { CTFontManagerRegisterFontsForURL(font as CFURL, .process, nil) }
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
            AppDelegate.configureDesktopWindow(w)
            guard let d = delegate, d.suppressInitialWindow else { return }
            w.alphaValue = 0
            DispatchQueue.main.async {
                guard d.suppressInitialWindow else { w.alphaValue = 1; return }
                w.orderOut(nil)
                w.close()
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
                CommandGroup(replacing: .appTermination) {
                    Button("Close to Menu Bar") { delegate.hideToMenuBar() }.keyboardShortcut("q")
                }
                CommandGroup(replacing: .newItem) {
                    Button("New Session") { IdeStore.shared.newChat() }.keyboardShortcut("n")
                    Button("Open Folder…") { IdeStore.shared.addProjectFolder() }.keyboardShortcut("o")
                }
                CommandGroup(after: .toolbar) {
                    Button("Agents") { IdeStore.shared.show(.agents) }.keyboardShortcut("1")
                    Button("Rules") { IdeStore.shared.show(.rules) }.keyboardShortcut("2")
                    Button("Knowledge Base") { IdeStore.shared.show(.knowledge) }.keyboardShortcut("3")
                    Button("Add-ons") { IdeStore.shared.show(.apps) }.keyboardShortcut("4")
                    Button("Settings") { IdeStore.shared.show(.devices) }.keyboardShortcut("5")
                    Button("Terminal") { IdeStore.shared.showTerm.toggle() }.keyboardShortcut("j")
                    Button("Refresh") { IdeStore.shared.refreshAll() }.keyboardShortcut("r")
                }
            }
        MenuBarExtra {
            Button("Dictate Everywhere (fn)") { VoiceEngine.shared.toggle(.superwhisper) }
            if !VoiceEngine.shared.lastTranscript.isEmpty {
                Button("Copy Last Dictation") { VoiceEngine.shared.copyManually(VoiceEngine.shared.lastTranscript) }
            }
            Button("Quick Bar (fn+Shift)") { QuickBar.shared.toggle() }
            Button("Agents & Tasks") {
                delegate.openMainWindowAction = { openWindow(id: "main") }
                delegate.showDesktopWindow()
                IdeStore.shared.show(.agents)
            }
            Button("Open Hive") {
                delegate.openMainWindowAction = { openWindow(id: "main") }
                delegate.showDesktopWindow()
            }
            Divider()
            Button("Quit Hive Completely") { delegate.quitCompletely() }
        } label: {
            Image(nsImage: Self.menuIcon)
                .onAppear { delegate.openMainWindowAction = { openWindow(id: "main") } }
        }
    }
}
