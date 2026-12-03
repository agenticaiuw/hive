import AppKit
import EventKit
import Foundation
import SwiftUI

// MARK: - EventKit Helper (`HiveIDE apple <json>`)

func runAppleEventKit(_ raw: String) {
    let req = (try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]) ?? [:]
    let act = (req["action"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    let store = EKEventStore(), iso = ISO8601DateFormatter(), isoF = ISO8601DateFormatter()
    isoF.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    func emit(_ o: [String: Any]) { if let d = try? JSONSerialization.data(withJSONObject: o) { print(String(decoding: d, as: UTF8.self)) } }
    func s(_ k: String) -> String { (req[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
    func dt(_ k: String) -> Date? { let t = s(k); return t.isEmpty ? nil : (isoF.date(from: t) ?? iso.date(from: t) ?? iso.date(from: t + "T09:00:00Z")) }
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
            emit(["ok": true, "count": evs.count, "events": Array(evs)])
        case "create_event":
            guard !s("title").isEmpty, let st = dt("start"), let en = dt("end"), let c = cal(.event, "calendar") ?? store.defaultCalendarForNewEvents else { emit(["error": "Missing title/start/end/calendar."]); return }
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

// MARK: - Models & Store

struct ProviderInfo: Identifiable { let id, label: String; var signedIn: Bool; var detail: String }
struct ChatEntry: Identifiable, Equatable { let id: Int; var who, text: String }
struct LocalThread: Identifiable { let id: Int; let provider, cwd: String; var title: String; var sessionId: String?; var running: Bool; var log: [ChatEntry] }
struct ProjectItem: Identifiable, Equatable { var id: String { slug }; let slug, title, path: String }
struct TaskItem: Identifiable, Equatable { let id: Int; let title, status, project: String }
struct RuleItem: Identifiable, Equatable { let id: Int; let text, scope: String }

@MainActor
final class IdeStore: ObservableObject {
    @Published var projects: [ProjectItem] = []
    @Published var tasks: [TaskItem] = []
    @Published var onlineNodes: [String] = []
    @Published var rules: [RuleItem] = []
    @Published var memoryLines: [String] = []
    @Published var providers: [ProviderInfo] = [
        .init(id: "codex", label: "Codex", signedIn: false, detail: "Checking…"),
        .init(id: "claude", label: "Claude Code", signedIn: false, detail: "Checking…"),
        .init(id: "antigravity", label: "Antigravity", signedIn: false, detail: "Checking…"),
    ]
    @Published var localThreads: [LocalThread] = []
    @Published var selectedProject = ""
    @Published var selectedChat: Int? = nil
    @Published var runTarget = "all"
    @Published var provider = "codex"
    @Published var mode = "build"
    @Published var effort = "default"
    @Published var sidebarTab = 0
    @Published var rightTab = 0
    @Published var showRight = true
    @Published var showTerm = false
    @Published var log: [ChatEntry] = []
    @Published var composer = ""
    @Published var statusNote = ""
    @Published var gitBranch = ""
    @Published var gitChanges: [(String, String)] = []
    @Published var selectedChange: String? = nil
    @Published var diffText = ""
    @Published var files: [String] = []
    @Published var selectedFile: String? = nil
    @Published var filePreview = ""
    @Published var commitMsg = ""
    @Published var termInput = ""
    @Published var termLog = ""
    @Published var sideInput = ""
    @Published var showBranchSheet = false
    @Published var branchInput = ""

    private var nextLocalId = -1
    private var timer: Timer?
    private var loginPath: String
    private var pollingState = false
    private var pollingChat = false

    init() {
        self.loginPath = "\(NSHomeDirectory())/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
        let shell = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh"
        let me = self
        Task.detached {
            let (_, p) = Self.runSync(shell, ["-lc", "echo \"$PATH\""], cwd: NSHomeDirectory(), pathEnv: "")
            let trimmed = p.trimmingCharacters(in: .whitespacesAndNewlines)
            await MainActor.run {
                if !trimmed.isEmpty { me.loginPath = trimmed }
                me.refreshProviders()
            }
        }
        refreshState(); refreshChat(); refreshWorkspace()
        timer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            guard let me = self else { return }
            Task { @MainActor in me.refreshState(); me.refreshChat() }
        }
    }

    var activeCwd: String {
        if let p = projects.first(where: { $0.slug == selectedProject }), !p.path.isEmpty { return p.path }
        let h = NSHomeDirectory() + "/hive"
        return FileManager.default.fileExists(atPath: h) ? h : NSHomeDirectory()
    }

    nonisolated static func findCli(_ name: String, pathEnv: String) -> String? {
        let dirs = pathEnv.split(separator: ":").map(String.init) + ["\(NSHomeDirectory())/.local/bin", "/opt/homebrew/bin", "/usr/local/bin", "\(NSHomeDirectory())/.claude/local"]
        return dirs.map { ($0 as NSString).appendingPathComponent(name) }.first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    private func api(_ method: String, _ path: String, body: [String: Any]? = nil, timeout: TimeInterval = 15) async -> Any? {
        guard let d = try? Data(contentsOf: URL(fileURLWithPath: NSHomeDirectory() + "/.config/hive/node.json")),
              let j = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
              let srv = j["server"] as? String, let tok = j["token"] as? String,
              let url = URL(string: (srv.hasPrefix("http://127.0.0.1:8790") ? "http://127.0.0.1:8790" : "http://127.0.0.1:8791") + path) else { return nil }
        var req = URLRequest(url: url, timeoutInterval: timeout)
        req.httpMethod = method; req.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization")
        if let body { req.setValue("application/json", forHTTPHeaderField: "Content-Type"); req.httpBody = try? JSONSerialization.data(withJSONObject: body) }
        guard let (data, resp) = try? await URLSession.shared.data(for: req), (resp as? HTTPURLResponse)?.statusCode == 200 else { return nil }
        return try? JSONSerialization.jsonObject(with: data)
    }

    func refreshAll() { refreshProviders(); refreshState(); refreshChat(); refreshWorkspace() }

    func refreshProviders() {
        let pe = loginPath
        Task.detached {
            let home = NSHomeDirectory(), fm = FileManager.default
            let cBin = Self.findCli("codex", pathEnv: pe), cIn = cBin != nil && fm.fileExists(atPath: "\(home)/.codex/auth.json")
            let codex = ProviderInfo(id: "codex", label: "Codex", signedIn: cIn, detail: cIn ? "Signed in" : (cBin != nil ? "Click Sign in" : "Not installed"))
            let clBin = Self.findCli("claude", pathEnv: pe)
            var clIn = false, clDet = clBin != nil ? "Click Sign in" : "Not installed"
            if let b = clBin {
                let (ok, out) = Self.runSync(b, ["auth", "status", "--json"], cwd: home, pathEnv: pe)
                if ok, let j = try? JSONSerialization.jsonObject(with: Data(out.utf8)) as? [String: Any], (j["loggedIn"] as? Bool) == true {
                    clIn = true; clDet = "Signed in (\(j["subscriptionType"] as? String ?? "active"))"
                }
            }
            let aBin = Self.findCli("agy", pathEnv: pe)
            var aIn = false, aDet = aBin != nil ? "Click Sign in" : "Not installed"
            if let b = aBin {
                let (_, ver) = Self.runSync(b, ["--version"], cwd: home, pathEnv: pe)
                if fm.fileExists(atPath: "\(home)/.gemini/antigravity/antigravity_state.pbtxt") || fm.fileExists(atPath: "\(home)/.gemini/antigravity/conversations") {
                    aIn = true; let v = ver.trimmingCharacters(in: .whitespacesAndNewlines); aDet = v.isEmpty ? "Signed in" : "Signed in (\(v))"
                }
            }
            let list = [codex, ProviderInfo(id: "claude", label: "Claude Code", signedIn: clIn, detail: clDet), ProviderInfo(id: "antigravity", label: "Antigravity", signedIn: aIn, detail: aDet)]
            await MainActor.run { [weak self] in self?.providers = list }
        }
    }

    func refreshState() {
        guard !pollingState else { return }
        pollingState = true
        Task {
            defer { pollingState = false }
            if let v = await api("GET", "/api/state?view=dashboard") as? [String: Any] {
                if let ps = v["projects"] as? [[String: Any]] {
                    let next = ps.map { ProjectItem(slug: $0["slug"] as? String ?? "", title: ($0["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? ($0["slug"] as? String ?? ""), path: $0["path"] as? String ?? "") }
                    if next != projects { projects = next }
                }
                if let ts = v["tasks"] as? [[String: Any]] {
                    let next = ts.prefix(60).map { TaskItem(id: $0["id"] as? Int ?? 0, title: $0["title"] as? String ?? "", status: $0["status"] as? String ?? "", project: $0["project"] as? String ?? "") }
                    if next != tasks { tasks = next }
                }
                if let ns = v["nodes"] as? [[String: Any]] {
                    let now = Int64(Date().timeIntervalSince1970 * 1000)
                    let next = ns.filter { now - ($0["seen"] as? Int64 ?? 0) < 90_000 }.compactMap { $0["name"] as? String }
                    if next != onlineNodes { onlineNodes = next }
                }
            }
            if sidebarTab == 2, let rs = await api("GET", "/api/rules") as? [[String: Any]] {
                let next = rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map { RuleItem(id: $0["id"] as? Int ?? 0, text: $0["text"] as? String ?? "", scope: $0["scope"] as? String ?? "") }
                if next != rules { rules = next }
            }
            if sidebarTab == 3, let m = await api("GET", "/api/memory") as? [String: Any] {
                let next = ["profile", "contacts", "playbooks"].flatMap { sec -> [String] in
                    guard let arr = m[sec] as? [[String: Any]], !arr.isEmpty else { return [] }
                    return ["— \(sec.uppercased()) —"] + arr.prefix(20).map { "\($0["key"] as? String ?? $0["name"] as? String ?? $0["host"] as? String ?? ""): \($0["value"] as? String ?? $0["email"] as? String ?? $0["steps"] as? String ?? "")" }
                }
                if next != memoryLines { memoryLines = next }
            }
        }
    }

    func refreshChat() {
        if let tid = selectedChat, tid < 0 { if let lt = localThreads.first(where: { $0.id == tid }), lt.log != log { log = lt.log }; return }
        if selectedChat == nil && runTarget != "all" { return }
        guard !pollingChat else { return }
        pollingChat = true
        let target = selectedChat
        Task {
            defer { pollingChat = false }
            let rows: [[String: Any]] = if let tid = target {
                (await api("GET", "/api/tasks/\(tid)?session=1&after=0") as? [String: Any])?["log"] as? [[String: Any]] ?? []
            } else { (await api("GET", "/api/orchestrator?page=recent") as? [[String: Any]]) ?? [] }
            if selectedChat == target && (target != nil || runTarget == "all") {
                let next = rows.enumerated().compactMap { i, row -> ChatEntry? in
                    let w = row["who"] as? String ?? ""
                    let txt = (row["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    return (w == "orchestrator input" || txt.isEmpty) ? nil : ChatEntry(id: i, who: w, text: txt)
                }
                if next != log { log = next }
            }
        }
    }

    func refreshWorkspace() {
        let cwd = activeCwd, pe = loginPath, sel = selectedChange, me = self
        Task.detached {
            let (_, stOut) = Self.runSync("/bin/sh", ["-c", "git status --porcelain=v1 -b 2>&1 || true"], cwd: cwd, pathEnv: pe)
            var br = ""; var ch: [(String, String)] = []
            for l in stOut.split(separator: "\n") {
                if l.hasPrefix("## ") { br = String(l.dropFirst(3)).components(separatedBy: "...").first ?? "" }
                else if l.count >= 4 { ch.append((String(l.prefix(2)).trimmingCharacters(in: .whitespaces), String(l.dropFirst(3)).trimmingCharacters(in: .whitespaces))) }
            }
            let dc = sel.map { "d=$(git diff --no-color HEAD -- '\($0.replacingOccurrences(of: "'", with: "'\\''"))' 2>/dev/null); [ -n \"$d\" ] && printf '%s' \"$d\" || sed -n '1,250p' '\($0.replacingOccurrences(of: "'", with: "'\\''"))' 2>/dev/null | sed 's/^/+ /'" } ?? "git diff --no-color | head -c 100000"
            let (_, diff) = Self.runSync("/bin/sh", ["-c", dc], cwd: cwd, pathEnv: pe)
            let (_, fls) = Self.runSync("/bin/sh", ["-c", "(git ls-files --cached --others --exclude-standard 2>/dev/null || find . -maxdepth 3 -not -path '*/.*' -not -path './target/*' | sed 's|^./||') | head -n 300"], cwd: cwd, pathEnv: pe)
            let (fBr, fCh, fFl) = (br, ch, fls.split(separator: "\n").map(String.init))
            await MainActor.run { me.gitBranch = fBr; me.gitChanges = fCh; me.diffText = diff; me.files = fFl }
        }
    }

    func openFile(_ rel: String) {
        selectedFile = rel
        let full = (activeCwd as NSString).appendingPathComponent(rel), me = self
        Task.detached {
            let text = (try? String(contentsOfFile: full, encoding: .utf8)).map { String($0.prefix(60_000)) } ?? "(unreadable)"
            await MainActor.run { if me.selectedFile == rel { me.filePreview = text } }
        }
    }

    func addProjectFolder() {
        let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; p.prompt = "Add Project"
        guard p.runModal() == .OK, let path = p.url?.path else { return }
        let name = URL(fileURLWithPath: path).lastPathComponent, slug = name.lowercased().replacingOccurrences(of: " ", with: "-")
        selectedProject = slug; projects.insert(.init(slug: slug, title: name, path: path), at: 0); refreshWorkspace()
        Task { _ = await api("POST", "/api/projects", body: ["slug": slug, "title": name, "path": path, "default_nodes": ["mac", "vm"]]); refreshState() }
    }

    func runGit(_ op: String, arg: String = "", create: Bool = false) {
        let q = { (x: String) in "'\(x.replacingOccurrences(of: "'", with: "'\\''"))'" }
        let cmd: String? = switch op {
        case "commit": arg.isEmpty ? nil : "git add -A && git commit -m \(q(arg))"
        case "push": "git push"; case "pull": "git pull --rebase"; case "pr": "gh pr create --draft --fill"
        case "revert": arg.isEmpty ? nil : "git checkout -- \(q(arg)) 2>/dev/null || rm -f \(q(arg))"
        case "checkout": arg.isEmpty ? nil : "git checkout \(create ? "-b " : "")\(q(arg))"
        default: nil
        }
        guard let cmd else { statusNote = "Missing git argument."; return }
        let cwd = activeCwd, pe = loginPath, me = self; statusNote = "git \(op)…"
        Task.detached {
            let (ok, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.statusNote = "git \(op) \(ok ? "ok" : "failed"): \(out.trimmingCharacters(in: .whitespacesAndNewlines).prefix(80))"; me.refreshWorkspace() }
        }
    }

    func runTerminalCommand() {
        let cmd = termInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
        termInput = ""; termLog += "$ \(cmd)\n"
        let cwd = activeCwd, pe = loginPath, me = self
        Task.detached {
            let (_, out) = Self.runSync("/bin/sh", ["-c", cmd], cwd: cwd, pathEnv: pe)
            await MainActor.run { me.termLog += out + (out.hasSuffix("\n") ? "" : "\n"); me.refreshWorkspace() }
        }
    }

    func loginProvider(_ id: String) {
        let cmd = id == "codex" ? "codex login" : id == "claude" ? "claude auth login" : "agy"
        statusNote = "Opening Terminal for \(id)…"
        Task.detached {
            _ = Self.runSync("/usr/bin/osascript", ["-e", "tell application \"Terminal\"\nactivate\ndo script \"\(cmd)\"\nend tell"], cwd: NSHomeDirectory(), pathEnv: "")
            for _ in 0..<10 { try? await Task.sleep(nanoseconds: 3_000_000_000); await MainActor.run { [weak self] in self?.refreshProviders() } }
        }
    }

    func connectAllHarnesses() {
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "/Applications/Hive.app/Contents/MacOS") + "/hive"
        statusNote = "Wiring MCP + hooks…"
        Task.detached {
            let (_, out) = Self.runSync(bin, ["connect", "all"], cwd: NSHomeDirectory(), pathEnv: "")
            await MainActor.run { [weak self] in self?.statusNote = String(out.replacingOccurrences(of: "\n", with: " · ").prefix(110)); self?.refreshProviders() }
        }
    }

    func send() {
        let text = composer.trimmingCharacters(in: .whitespacesAndNewlines); guard !text.isEmpty else { return }; composer = ""
        if runTarget == "local" || (selectedChat ?? 0) < 0 { sendLocal(text); return }
        let bodyText = mode == "plan" ? "[PLAN MODE: outline a plan and wait before editing]\n\(text)" : text
        let tid = selectedChat, proj = selectedProject, cwd = activeCwd, m = mode, eff = effort, prov = provider; statusNote = "Sending to Orchestrator…"
        Task {
            let ok = if let tid { await api("POST", "/api/tasks/\(tid)/message", body: ["text": bodyText], timeout: 30) }
                     else { await api("POST", "/api/requests?wait=1", body: ["text": bodyText, "node": "mac", "context": ["project": proj, "folder": cwd, "mode": m, "effort": eff, "provider": prov]], timeout: 170) }
            statusNote = ok != nil ? "Sent" : "Server unreachable (switch to This Folder to run locally)"
            refreshState(); refreshChat()
        }
    }

    nonisolated static func localCliArgs(prov: String, text: String, cwd: String, mode: String, effort: String, sid: String?) -> [String] {
        switch prov {
        case "codex":
            if let s = sid { return ["exec", "resume", s, "--json", text] }
            var a = ["exec", "--json", "--skip-git-repo-check", "--cd", cwd]
            a += mode == "plan" ? ["-s", "read-only", text] : ["--dangerously-bypass-approvals-and-sandbox", text]
            return a
        case "claude":
            var a = ["-p", text, "--output-format", "stream-json", "--verbose", "--permission-mode", mode == "plan" ? "plan" : "bypassPermissions"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if let s = sid { a += ["--resume", s] }
            return a
        default:
            var a = ["--output-format", "stream-json", "--mode", mode == "plan" ? "plan" : "auto"]
            if mode != "plan" { a.append("--dangerously-skip-permissions") }
            if effort == "fast" { a += ["--effort", "low"] } else if effort == "deep" { a += ["--effort", "high"] }
            if let s = sid { a += ["--conversation", s] }
            return a + ["--print", text]
        }
    }

    private func handleLocalEvent(_ tid: Int, _ prov: String, _ v: [String: Any], _ saw: inout Bool) {
        if prov == "codex" {
            if v["type"] as? String == "thread.started", let s = v["thread_id"] as? String { setSession(tid, s) }
            if v["type"] as? String == "item.completed", let it = v["item"] as? [String: Any] {
                let k = it["type"] as? String ?? ""
                if k == "agent_message", let t = it["text"] as? String, !t.isEmpty { saw = true; appendLocal(tid, "agent", t) }
                else if k == "command_execution" || k == "file_change" { appendLocal(tid, "tool", "\(k): \(it["command"] as? String ?? "")") }
            }
        } else if prov == "claude" {
            if v["type"] as? String == "system", let s = v["session_id"] as? String { setSession(tid, s) }
            if v["type"] as? String == "assistant", let bs = (v["message"] as? [String: Any])?["content"] as? [[String: Any]] {
                for b in bs {
                    if b["type"] as? String == "text", let t = b["text"] as? String, !t.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { saw = true; appendLocal(tid, "agent", t) }
                    else if b["type"] as? String == "tool_use", let n = b["name"] as? String { appendLocal(tid, "tool", "▸ \(n)") }
                }
            }
        } else {
            if let c = (v["conversation_id"] as? String) ?? ((v["result"] as? [String: Any])?["conversation_id"] as? String) { setSession(tid, c) }
            if v["event"] as? String == "step_update", let d = (v["step_update"] as? [String: Any])?["text_delta"] as? String, !d.isEmpty { saw = true; appendDelta(tid, d) }
            else if v["event"] as? String == "result", !saw, let r = (v["result"] as? [String: Any])?["response"] as? String, !r.isEmpty { saw = true; appendLocal(tid, "agent", r) }
        }
    }

    private func sendLocal(_ text: String) {
        let tid: Int, prov: String, cwd: String, sid: String?
        if let cur = selectedChat, cur < 0, let i = localThreads.firstIndex(where: { $0.id == cur }) {
            localThreads[i].running = true; localThreads[i].log.append(.init(id: localThreads[i].log.count, who: "owner", text: text)); log = localThreads[i].log
            tid = cur; prov = localThreads[i].provider; cwd = localThreads[i].cwd; sid = localThreads[i].sessionId
        } else {
            let id = nextLocalId; nextLocalId -= 1
            let lt = LocalThread(id: id, provider: provider, cwd: activeCwd, title: String(text.prefix(36)), sessionId: nil, running: true, log: [.init(id: 0, who: "owner", text: text)])
            localThreads.insert(lt, at: 0); selectedChat = id; log = lt.log; tid = id; prov = provider; cwd = activeCwd; sid = nil
        }
        let m = mode, eff = effort, pe = loginPath, me = self; statusNote = "Running \(prov)…"
        Task.detached {
            let binName = prov == "antigravity" ? "agy" : prov
            guard let bin = Self.findCli(binName, pathEnv: pe) else {
                await MainActor.run { me.appendLocal(tid, "needs you", "\(binName) not found.", true) }
                return
            }
            let p = Process(), outP = Pipe(), errP = Pipe()
            p.executableURL = URL(fileURLWithPath: bin)
            p.arguments = Self.localCliArgs(prov: prov, text: text, cwd: cwd, mode: m, effort: eff, sid: sid)
            p.currentDirectoryURL = URL(fileURLWithPath: cwd)
            var env = ProcessInfo.processInfo.environment; env["PATH"] = pe; p.environment = env
            p.standardInput = FileHandle.nullDevice; p.standardOutput = outP; p.standardError = errP
            do { try p.run() } catch {
                await MainActor.run { me.appendLocal(tid, "needs you", error.localizedDescription, true) }
                return
            }
            var saw = false
            do {
                for try await line in outP.fileHandleForReading.bytes.lines {
                    guard let data = line.data(using: .utf8) else { continue }
                    let alreadySaw = saw
                    let had = await MainActor.run { () -> Bool in
                        guard let v = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return false }
                        var localSaw = alreadySaw
                        me.handleLocalEvent(tid, prov, v, &localSaw)
                        return localSaw
                    }
                    saw = saw || had
                }
            } catch {}
            p.waitUntilExit()
            let errText = String(decoding: errP.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            let hadText = saw
            await MainActor.run {
                if p.terminationStatus != 0 && !hadText { me.appendLocal(tid, "needs you", errText.isEmpty ? "\(prov) failed. Check Accounts." : errText, true) }
                else { me.finishLocal(tid, prov) }
            }
        }
    }

    private func setSession(_ tid: Int, _ sid: String) { if let i = localThreads.firstIndex(where: { $0.id == tid }) { localThreads[i].sessionId = sid } }
    private func appendLocal(_ tid: Int, _ who: String, _ text: String, _ done: Bool = false) {
        if let i = localThreads.firstIndex(where: { $0.id == tid }) {
            localThreads[i].log.append(.init(id: localThreads[i].log.count, who: who, text: text))
            if done { localThreads[i].running = false; statusNote = "Done" }
            if selectedChat == tid { log = localThreads[i].log }
        }
        if done { refreshWorkspace() }
    }
    private func appendDelta(_ tid: Int, _ d: String) {
        if let i = localThreads.firstIndex(where: { $0.id == tid }) {
            if localThreads[i].log.last?.who == "agent" { localThreads[i].log[localThreads[i].log.count - 1].text += d }
            else { localThreads[i].log.append(.init(id: localThreads[i].log.count, who: "agent", text: d)) }
            if selectedChat == tid { log = localThreads[i].log }
        }
    }
    private func finishLocal(_ tid: Int, _ prov: String) {
        if let i = localThreads.firstIndex(where: { $0.id == tid }) { localThreads[i].running = false }
        statusNote = "\(prov) ready"; refreshWorkspace()
    }

    func addRuleOrMemory() {
        let t = sideInput.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty else { return }; sideInput = ""
        let tab = sidebarTab, proj = selectedProject
        Task {
            if tab == 2 { _ = await api("POST", "/api/rules", body: ["text": t, "quote": t, "scope": proj.isEmpty ? "" : "project:\(proj)"]) }
            else if tab == 3 {
                let p = t.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
                _ = await api("POST", "/api/memory", body: ["action": "save_profile", "key": p.count == 2 ? p[0] : "note", "value": p.count == 2 ? p[1] : t])
            }
            refreshState()
        }
    }
    func deleteRule(_ id: Int) { Task { _ = await api("DELETE", "/api/rules/\(id)"); refreshState() } }
    func dropSelectedTask() { guard let tid = selectedChat, tid > 0 else { return }; Task { _ = await api("POST", "/api/tasks/\(tid)/drop"); refreshState() } }

    nonisolated static func runSync(_ exe: String, _ args: [String], cwd: String, pathEnv: String) -> (Bool, String) {
        let p = Process(), pipe = Pipe()
        p.executableURL = URL(fileURLWithPath: exe); p.arguments = args; p.currentDirectoryURL = URL(fileURLWithPath: cwd)
        if !pathEnv.isEmpty { var e = ProcessInfo.processInfo.environment; e["PATH"] = pathEnv; p.environment = e }
        p.standardInput = FileHandle.nullDevice; p.standardOutput = pipe; p.standardError = pipe
        do { try p.run() } catch { return (false, error.localizedDescription) }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return (p.terminationStatus == 0, String(decoding: data, as: UTF8.self))
    }
}

// MARK: - SwiftUI Views

struct ContentView: View {
    @StateObject var st = IdeStore()
    private let bg = Color(red: 0.067, green: 0.067, blue: 0.082), panel = Color(red: 0.082, green: 0.082, blue: 0.098)

    var body: some View {
        VStack(spacing: 0) {
            topBar; Divider()
            HStack(spacing: 0) { sidebar.frame(width: 264); Divider(); centerPane; if st.showRight { Divider(); rightPane.frame(width: 360) } }
        }.background(bg).preferredColorScheme(.dark).sheet(isPresented: $st.showBranchSheet) { branchSheet }
    }

    var topBar: some View {
        HStack(spacing: 8) {
            Text("Hive").font(.system(size: 15, weight: .bold)).foregroundColor(.orange)
            Picker("", selection: $st.selectedProject) { Text("All Projects").tag(""); ForEach(st.projects) { Text($0.title).tag($0.slug) } }
                .frame(width: 150).onChange(of: st.selectedProject) { _, _ in st.refreshWorkspace() }
            Button("+ Folder") { st.addProjectFolder() }
            Button("⎇ \(st.gitBranch.isEmpty ? "—" : "\(st.gitBranch) (\(st.gitChanges.count))")") { st.branchInput = st.gitBranch; st.showBranchSheet = true }
            Picker("", selection: $st.mode) { Text("Build").tag("build"); Text("Plan").tag("plan") }.pickerStyle(.segmented).frame(width: 110)
            Picker("", selection: $st.effort) { Text("Default").tag("default"); Text("Fast").tag("fast"); Text("Deep").tag("deep") }.frame(width: 90)
            Button("+ Thread") { st.runTarget = "local"; st.selectedChat = nil; st.log = [] }.keyboardShortcut("n", modifiers: .command)
            Spacer()
            Text(st.onlineNodes.isEmpty ? "● Server" : "● " + st.onlineNodes.prefix(3).joined(separator: "  ● ")).font(.caption).foregroundColor(.secondary).lineLimit(1)
            Button("Changes") { st.showRight.toggle(); if st.showRight { st.refreshWorkspace() } }.keyboardShortcut("d", modifiers: .command)
            Button("Terminal") { st.showTerm.toggle() }.keyboardShortcut("j", modifiers: .command)
            Button("↻") { st.refreshAll() }.keyboardShortcut("r", modifiers: .command)
        }.padding(.horizontal, 12).padding(.vertical, 8).background(panel)
    }

    var sidebar: some View {
        VStack(spacing: 8) {
            Picker("", selection: $st.sidebarTab) { Text("Threads").tag(0); Text("Accounts").tag(1); Text("Rules").tag(2); Text("Memory").tag(3) }
                .pickerStyle(.segmented).padding(.horizontal, 8).padding(.top, 8).onChange(of: st.sidebarTab) { _, _ in st.refreshState() }
            if st.sidebarTab == 2 || st.sidebarTab == 3 {
                HStack { TextField(st.sidebarTab == 2 ? "Add rule…" : "key: value…", text: $st.sideInput).onSubmit { st.addRuleOrMemory() }; Button("+") { st.addRuleOrMemory() } }.padding(.horizontal, 8)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 4) {
                    if st.sidebarTab == 0 {
                        sideRow("★ Orchestrator", st.selectedChat == nil && st.runTarget == "all") { st.runTarget = "all"; st.selectedChat = nil; st.refreshChat() }
                        if !st.localThreads.isEmpty {
                            Text("LOCAL THREADS").font(.caption2).foregroundColor(.secondary).padding(.top, 6).padding(.horizontal, 8)
                            ForEach(st.localThreads) { lt in sideRow("\(lt.running ? "🟡" : "🟢") [\(lt.provider)] \(lt.title)", st.selectedChat == lt.id) { st.runTarget = "local"; st.provider = lt.provider; st.selectedChat = lt.id; st.log = lt.log } }
                        }
                        Text("HIVE TASKS").font(.caption2).foregroundColor(.secondary).padding(.top, 6).padding(.horizontal, 8)
                        ForEach(st.tasks.filter { st.selectedProject.isEmpty || $0.project == st.selectedProject }) { t in
                            sideRow("\(t.status == "needs" ? "🔴" : (t.status == "working" || t.status == "open") ? "🟡" : "○") \(t.project.isEmpty ? "" : "[\(t.project)] ")\(t.title)", st.selectedChat == t.id) { st.runTarget = "all"; st.selectedChat = t.id; st.refreshChat() }
                        }
                    } else if st.sidebarTab == 1 {
                        Text("HIVE SERVER").font(.caption2).foregroundColor(.secondary).padding(.top, 4).padding(.horizontal, 8)
                        accountRow("Hive Server", !st.onlineNodes.isEmpty, st.onlineNodes.isEmpty ? "Connecting…" : "Connected · \(st.onlineNodes.count) device(s) online", st.runTarget == "all", "Open Orchestrator", { st.runTarget = "all"; st.selectedChat = nil; st.sidebarTab = 0; st.refreshChat() }, nil)
                        Text("AI SUBSCRIPTIONS").font(.caption2).foregroundColor(.secondary).padding(.top, 8).padding(.horizontal, 8)
                        ForEach(st.providers) { p in accountRow(p.label, p.signedIn, p.detail, st.provider == p.id, "Use Locally", { st.runTarget = "local"; st.provider = p.id; st.selectedChat = nil; st.log = []; st.sidebarTab = 0 }, { st.loginProvider(p.id) }) }
                        Divider().padding(.vertical, 6)
                        Button("⚡ Wire MCP + Hooks (All)") { st.connectAllHarnesses() }.frame(maxWidth: .infinity).padding(.horizontal, 8)
                    } else if st.sidebarTab == 2 {
                        ForEach(st.rules) { r in HStack { Text("R\(r.id) \(r.scope.isEmpty ? "" : "[\(r.scope)] ")\(r.text)").font(.caption).lineLimit(2); Spacer(); Button("×") { st.deleteRule(r.id) }.buttonStyle(.borderless) }.padding(.horizontal, 8).padding(.vertical, 4) }
                    } else {
                        ForEach(Array(st.memoryLines.enumerated()), id: \.offset) { _, l in Text(l).font(.caption).foregroundColor(l.hasPrefix("—") ? .orange : .primary).padding(.horizontal, 8).padding(.vertical, 2) }
                    }
                }.padding(.bottom, 12)
            }
        }.background(panel)
    }

    func sideRow(_ title: String, _ sel: Bool, _ action: @escaping () -> Void) -> some View {
        Button(action: action) { Text(title).font(.system(size: 12.5)).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).padding(.vertical, 6).background(sel ? Color.orange.opacity(0.18) : .clear).cornerRadius(6) }.buttonStyle(.plain).padding(.horizontal, 6)
    }

    func accountRow(_ name: String, _ signedIn: Bool, _ detail: String, _ active: Bool, _ useLabel: String, _ onUse: @escaping () -> Void, _ onLogin: (() -> Void)?) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack { Circle().fill(signedIn ? Color.green : .red).frame(width: 8, height: 8); Text(name).font(.system(size: 13, weight: .semibold)); Spacer(); if active { Text("Active").font(.caption2).foregroundColor(.orange) } }
            Text(detail).font(.caption).foregroundColor(.secondary)
            HStack { Button(useLabel, action: onUse).controlSize(.small); if let onLogin { Button(signedIn ? "Re-sign in" : "Sign in", action: onLogin).controlSize(.small) } }
        }.padding(10).background(Color.white.opacity(0.04)).cornerRadius(8).padding(.horizontal, 8)
    }

    var centerPane: some View {
        VStack(spacing: 0) {
            HStack { Text(chatHeader).font(.system(size: 13.5, weight: .semibold)); Spacer(); if let tid = st.selectedChat, tid > 0 { Button("Drop") { st.dropSelectedTask() }.controlSize(.small) } }.padding(.horizontal, 14).padding(.vertical, 9).background(panel)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if st.log.isEmpty { Text("Pick a project folder above, choose All Devices or This Folder with Codex / Claude Code / Antigravity below, and start building.").foregroundColor(.secondary).padding(.top, 20) }
                        ForEach(st.log) { r in
                            let isOwner = r.who.hasPrefix("owner")
                            VStack(alignment: .leading, spacing: 4) {
                                Text(r.who.uppercased()).font(.caption2.bold()).foregroundColor(isOwner ? .orange : r.who == "needs you" ? .red : r.who == "tool" ? .secondary : .blue)
                                Text(r.text).font(r.who == "tool" ? .system(size: 11.5, design: .monospaced) : .system(size: 13.5)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            }.padding(10).background(Color.white.opacity(isOwner ? 0.06 : 0.025)).cornerRadius(8)
                        }
                        Color.clear.frame(height: 1).id("bottom")
                    }.padding(14)
                }
                .onAppear { DispatchQueue.main.async { proxy.scrollTo("bottom", anchor: .bottom) } }
                .onChange(of: st.log) { _, _ in DispatchQueue.main.async { proxy.scrollTo("bottom", anchor: .bottom) } }
            }
            VStack(spacing: 6) {
                TextEditor(text: $st.composer).font(.system(size: 13.5)).frame(height: 64).scrollContentBackground(.hidden).padding(6).background(Color.white.opacity(0.05)).cornerRadius(8)
                HStack(spacing: 8) {
                    Picker("", selection: $st.runTarget) { Text("All Devices").tag("all"); Text("This Folder").tag("local") }
                        .pickerStyle(.segmented).frame(width: 175)
                        .onChange(of: st.runTarget) { _, next in
                            if next == "all" { if (st.selectedChat ?? 0) < 0 { st.selectedChat = nil }; st.refreshChat() }
                            else if (st.selectedChat ?? 0) >= 0 { st.selectedChat = nil; st.log = [] }
                        }
                    Picker("", selection: $st.provider) { Text("Codex").tag("codex"); Text("Claude Code").tag("claude"); Text("Antigravity").tag("antigravity") }.frame(width: 126)
                    Button("@ File") { if let f = st.selectedFile ?? st.selectedChange { st.composer += (st.composer.isEmpty ? "" : " ") + "@\(f) " } }.controlSize(.small)
                    Text(st.statusNote.isEmpty ? st.providers.map { "\($0.label) \($0.signedIn ? "✓" : "○")" }.joined(separator: " · ") : st.statusNote).font(.caption).foregroundColor(.secondary).lineLimit(1)
                    Spacer()
                    Button("Send ↵") { st.send() }.keyboardShortcut(.return, modifiers: .command).buttonStyle(.borderedProminent).tint(.orange)
                }
            }.padding(10).background(panel)
            if st.showTerm {
                Divider()
                VStack(spacing: 4) {
                    HStack { Text("TERMINAL · \(st.activeCwd)").font(.caption.bold()).foregroundColor(.orange); Spacer(); Button("Clear") { st.termLog = "" }.controlSize(.small) }
                    ScrollView { Text(st.termLog.isEmpty ? "$ Ready" : st.termLog).font(.system(size: 11.5, design: .monospaced)).foregroundColor(.green.opacity(0.85)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }.frame(height: 120)
                    TextField("$ Run shell command…", text: $st.termInput).font(.system(size: 12, design: .monospaced)).onSubmit { st.runTerminalCommand() }
                }.padding(8).background(Color.black.opacity(0.4))
            }
        }
    }

    var rightPane: some View {
        VStack(spacing: 8) {
            Picker("", selection: $st.rightTab) { Text("Changes").tag(0); Text("Files").tag(1) }.pickerStyle(.segmented).padding(.horizontal, 8).padding(.top, 8)
            if st.rightTab == 0 {
                VStack(spacing: 6) {
                    HStack { TextField("Commit message…", text: $st.commitMsg).onSubmit { st.runGit("commit", arg: st.commitMsg); st.commitMsg = "" }; Button("Commit") { st.runGit("commit", arg: st.commitMsg); st.commitMsg = "" } }
                    HStack(spacing: 6) { Button("Push") { st.runGit("push") }; Button("Pull") { st.runGit("pull") }; Button("Draft PR") { st.runGit("pr") }; Button("Revert") { st.runGit("revert", arg: st.selectedChange ?? "") } }.controlSize(.small)
                }.padding(.horizontal, 8)
                List(st.gitChanges, id: \.1) { c, p in Button("\(c)  \(p)") { st.selectedChange = p; st.refreshWorkspace() }.buttonStyle(.plain).font(.system(size: 12, design: .monospaced)) }.frame(height: 160).scrollContentBackground(.hidden)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 1) {
                        ForEach(Array((st.diffText.isEmpty ? "Working tree clean." : st.diffText).split(separator: "\n", omittingEmptySubsequences: false).enumerated()), id: \.offset) { _, l in
                            let s = String(l); Text(s).font(.system(size: 11, design: .monospaced)).foregroundColor(s.hasPrefix("+") ? .green : s.hasPrefix("-") ? .red : s.hasPrefix("@@") ? .blue : .primary).frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }.padding(8)
                }.background(Color.black.opacity(0.25))
            } else {
                List(st.files, id: \.self) { f in Button("📄 \(f)") { st.openFile(f) }.buttonStyle(.plain).font(.system(size: 12, design: .monospaced)) }.frame(height: 200).scrollContentBackground(.hidden)
                ScrollView { Text(st.filePreview.isEmpty ? "Click a file above to inspect it." : st.filePreview).font(.system(size: 11, design: .monospaced)).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(8) }.background(Color.black.opacity(0.25))
            }
        }.background(panel)
    }

    var branchSheet: some View {
        VStack(spacing: 12) {
            Text("Switch or create git branch").font(.headline)
            Text("Prefix with '+' to create a new branch.").font(.caption).foregroundColor(.secondary)
            TextField("branch-name", text: $st.branchInput).frame(width: 260)
            HStack {
                Button("Cancel") { st.showBranchSheet = false }
                Button("Checkout") {
                    let raw = st.branchInput.trimmingCharacters(in: .whitespaces)
                    if raw.hasPrefix("+") { st.runGit("checkout", arg: String(raw.dropFirst()), create: true) } else if !raw.isEmpty { st.runGit("checkout", arg: raw) }
                    st.showBranchSheet = false
                }.buttonStyle(.borderedProminent)
            }
        }.padding(20)
    }

    var chatHeader: String {
        if let tid = st.selectedChat {
            if tid < 0, let lt = st.localThreads.first(where: { $0.id == tid }) { return "\(lt.provider.uppercased()) · \(lt.title)" }
            if let t = st.tasks.first(where: { $0.id == tid }) { return "#\(tid) · \(t.title) [\(t.status)]" }
            return "Task #\(tid)"
        }
        return st.runTarget == "all" ? "Orchestrator · All Devices" : "\(st.provider.uppercased()) · This Folder"
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    private var daemon: Process?
    func applicationDidFinishLaunching(_ notification: Notification) {
        let bin = ((Bundle.main.executablePath as NSString?)?.deletingLastPathComponent ?? "") + "/hive"
        if FileManager.default.isExecutableFile(atPath: bin) {
            let p = Process(); p.executableURL = URL(fileURLWithPath: bin); p.arguments = ["daemon"]; try? p.run(); daemon = p
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationWillTerminate(_ notification: Notification) { daemon?.terminate() }
}

@main
enum HiveEntry {
    static func main() {
        if CommandLine.arguments.count >= 3 && CommandLine.arguments[1] == "apple" { runAppleEventKit(CommandLine.arguments[2]); exit(0) }
        HiveIDEApp.main()
    }
}

struct HiveIDEApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var delegate
    var body: some Scene {
        WindowGroup("Hive") { ContentView().frame(minWidth: 960, minHeight: 620) }.defaultSize(width: 1380, height: 840)
        MenuBarExtra("Hive", systemImage: "hexagon.fill") {
            Button("Open Hive") { NSApp.activate(ignoringOtherApps: true) }; Divider(); Button("Quit Hive") { NSApp.terminate(nil) }
        }
    }
}
