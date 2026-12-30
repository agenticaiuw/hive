import EventKit
import Foundation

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
