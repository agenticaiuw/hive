import AppKit
import ApplicationServices
import SQLite3

enum AntigravityBridge {
    private static let genericTitles: Set<String> = ["antigravity", "google antigravity", "untitled", "new conversation", "conversation", "hive", "chat", "agent"]
    private static let defaultConfigDir = (NSHomeDirectory() as NSString).appendingPathComponent(".config/hive")
    private static let defaultTitlesPath = (defaultConfigDir as NSString).appendingPathComponent("agy-desktop-titles.json")
    private static let defaultInboxDirtyPath = (defaultConfigDir as NSString).appendingPathComponent("inbox-dirty.json")

    struct ActivitySnapshot: Equatable {
        let transcriptSize: UInt64; let stepCount: Int64; let lastUserInputTime: String; let status: String
    }

    static func desktopSessionId(from agentName: String, home: String = NSHomeDirectory()) -> String? {
        guard agentName.hasPrefix("antigravity:"), let sid = externalSessionId(from: agentName) else { return nil }
        var isDir: ObjCBool = false
        let dir = (home as NSString).appendingPathComponent(".gemini/antigravity/brain/\(sid)")
        return FileManager.default.fileExists(atPath: dir, isDirectory: &isDir) && isDir.boolValue ? sid : nil
    }

    static func externalSessionId(from agentName: String) -> String? {
        guard let idx = agentName.firstIndex(of: ":"), ["antigravity", "claude", "codex", "cursor", "gemini"].contains(agentName[..<idx].lowercased()) else { return nil }
        let sid = agentName[agentName.index(after: idx)...].trimmingCharacters(in: .whitespacesAndNewlines)
        return (!sid.isEmpty && !sid.contains("/") && !sid.contains("..") && sid.rangeOfCharacter(from: .whitespacesAndNewlines) == nil) ? sid : nil
    }

    static func parseAnnotationTitle(_ raw: String) -> String? {
        guard let range = raw.range(of: #"title:\s*"((?:[^"\\]|\\.)*)""#, options: .regularExpression) else { return nil }
        let matched = String(raw[range])
        guard let q1 = matched.firstIndex(of: "\""), let q2 = matched.lastIndex(of: "\""), q1 < q2 else { return nil }
        var out = ""; var esc = false
        for ch in matched[matched.index(after: q1)..<q2] {
            if esc { out.append(ch == "n" ? "\n" : ch); esc = false } else if ch == "\\" { esc = true } else { out.append(ch) }
        }
        let t = out.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? nil : t
    }

    static func summaryDbRow(for sid: String, home: String = NSHomeDirectory()) -> (title: String, stepCount: Int64, lastUserInputTime: String, status: String)? {
        let key = sid.trimmingCharacters(in: .whitespacesAndNewlines)
        let dbPath = (home as NSString).appendingPathComponent(".gemini/antigravity/conversation_summaries.db")
        guard !key.isEmpty, FileManager.default.fileExists(atPath: dbPath) else { return nil }
        var db: OpaquePointer?; defer { if let db { sqlite3_close(db) } }
        guard sqlite3_open_v2(dbPath, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK, let db else { return nil }
        sqlite3_busy_timeout(db, 100)
        var stmt: OpaquePointer?; defer { if let stmt { sqlite3_finalize(stmt) } }
        let sql = "SELECT coalesce(title,''), coalesce(step_count,0), coalesce(last_user_input_time,''), coalesce(status,'') FROM conversation_summaries WHERE conversation_id=?1 LIMIT 1"
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK, let stmt else { return nil }
        sqlite3_bind_text(stmt, 1, (key as NSString).utf8String, -1, nil)
        guard sqlite3_step(stmt) == SQLITE_ROW else { return nil }
        let col: (Int32) -> String = { i in sqlite3_column_text(stmt, i).map { String(cString: $0) } ?? "" }
        return (col(0).trimmingCharacters(in: .whitespacesAndNewlines), sqlite3_column_int64(stmt, 1), col(2), col(3))
    }

    static func cachedTitle(for sid: String, mapPath: String = defaultTitlesPath) -> String? {
        let key = sid.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty, let data = FileManager.default.contents(atPath: mapPath),
              let dict = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let title = ((dict[key] as? [String: Any])?["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty else { return nil }
        return title
    }

    static func candidateTitles(for sid: String, fallbackTitles: [String] = [], home: String = NSHomeDirectory(), mapPath: String = defaultTitlesPath) -> [String] {
        let annPath = (home as NSString).appendingPathComponent(".gemini/antigravity/annotations/\(sid.trimmingCharacters(in: .whitespacesAndNewlines)).pbtxt")
        let raw = [(try? String(contentsOfFile: annPath, encoding: .utf8)).flatMap(parseAnnotationTitle), summaryDbRow(for: sid, home: home)?.title, cachedTitle(for: sid, mapPath: mapPath)].compactMap { $0 } + fallbackTitles
        var seen: Set<String> = [], out: [String] = []
        for s in raw.map({ $0.trimmingCharacters(in: .whitespacesAndNewlines) }) where !s.isEmpty && titlesMatch(windowTitle: s, expected: s) && seen.insert(norm(s)).inserted { out.append(s) }
        return out
    }
    static func resolveTitle(for sid: String, home: String = NSHomeDirectory(), mapPath: String = defaultTitlesPath) -> String? { candidateTitles(for: sid, home: home, mapPath: mapPath).first }

    static func activitySnapshot(for sid: String, home: String = NSHomeDirectory()) -> ActivitySnapshot {
        let tx = (home as NSString).appendingPathComponent(".gemini/antigravity/brain/\(sid)/.system_generated/logs/transcript.jsonl")
        let size = (try? FileManager.default.attributesOfItem(atPath: tx)[.size] as? NSNumber)?.uint64Value ?? 0
        let row = summaryDbRow(for: sid, home: home)
        return ActivitySnapshot(transcriptSize: size, stepCount: row?.stepCount ?? 0, lastUserInputTime: row?.lastUserInputTime ?? "", status: row?.status ?? "")
    }

    static func didAdvance(from before: ActivitySnapshot, to after: ActivitySnapshot, sid: String = "", sentText: String = "", home: String = NSHomeDirectory()) -> Bool {
        if !after.lastUserInputTime.isEmpty && after.lastUserInputTime != before.lastUserInputTime { return true }
        guard !sid.isEmpty, after.transcriptSize > before.transcriptSize else { return false }
        let tx = (home as NSString).appendingPathComponent(".gemini/antigravity/brain/\(sid)/.system_generated/logs/transcript.jsonl")
        guard let fh = FileHandle(forReadingAtPath: tx) else { return false }
        defer { try? fh.close() }
        do { try fh.seek(toOffset: before.transcriptSize) } catch { return false }
        let chunk = (try? fh.read(upToCount: 65_536)) ?? Data()
        guard let tail = String(data: chunk, encoding: .utf8), !tail.isEmpty else { return false }
        let needle = String(norm(sentText).prefix(40))
        return tail.split(separator: "\n").contains { line in
            guard line.contains("\"USER_INPUT\""),
                  let obj = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any],
                  (obj["type"] as? String) == "USER_INPUT" else { return false }
            if needle.isEmpty { return true }
            let body = norm((obj["content"] as? String) ?? (obj["text"] as? String) ?? "")
            return body.contains(needle)
        }
    }

    static func appendLocalAttachmentHints(text: String, localFiles: [URL]) -> String {
        let paths = localFiles.map(\.path).filter { !$0.isEmpty && FileManager.default.fileExists(atPath: $0) && !text.contains($0) }
        guard !paths.isEmpty else { return text }
        let hint = paths.map { "Local attachment on Mac: \($0)" }.joined(separator: "\n")
        return text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? hint : "\(text)\n\n\(hint)"
    }

    static func sessionAliases(for sid: String, configDir: String = defaultConfigDir) -> [String] {
        let clean: (String) -> String = { String($0.trimmingCharacters(in: .whitespacesAndNewlines).filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }.prefix(96)) }
        let base = clean(sid); guard !base.isEmpty else { return [] }
        var out = [base]
        guard let data = FileManager.default.contents(atPath: (configDir as NSString).appendingPathComponent("hook-state.json")),
              let sessions = ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any])?["sessions"] as? [String: [String: Any]] else { return out }
        for raw in ((sessions[base]?["runtime_aliases"] as? [String]) ?? []) + [sessions[base]?["session_alias"] as? String].compactMap({ $0 }) { let c = clean(raw); if !c.isEmpty && !out.contains(c) { out.append(c) } }
        for (k, v) in sessions where (v["session_alias"] as? String).map(clean) == base { let c = clean(k); if !c.isEmpty && !out.contains(c) { out.append(c) } }
        return out
    }

    static func markInboxDirty(agentName: String, path: String = defaultInboxDirtyPath, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        guard let sid = externalSessionId(from: agentName) else { return }
        let cfgDir = (path as NSString).deletingLastPathComponent
        var map = (try? Data(contentsOf: URL(fileURLWithPath: path))).flatMap { try? JSONDecoder().decode([String: Int64].self, from: $0) } ?? [:]
        for key in sessionAliases(for: sid, configDir: cfgDir) { map[key] = max(nowMs, (map[key] ?? 0) + 1) }
        if map.count > 64 { let keep = Set(map.sorted { $0.value > $1.value }.prefix(64).map(\.key)); map = map.filter { keep.contains($0.key) } }
        guard let data = try? JSONEncoder().encode(map) else { return }
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }

    static func titlesMatch(windowTitle: String, expected: String) -> Bool {
        let (eBase, eTrunc) = stripEllipsis(norm(expected)), wNorm = norm(windowTitle)
        guard !eBase.isEmpty, !wNorm.isEmpty, !genericTitles.contains(eBase), (eTrunc ? eBase.count >= 8 : eBase.count >= 3) else { return false }
        var segs = [wNorm]
        for sep in [" — ", " – ", " - ", " | "] where wNorm.contains(sep) { segs.append(contentsOf: wNorm.components(separatedBy: sep).map(norm)) }
        return segs.contains { seg in
            let (wBase, wTrunc) = stripEllipsis(seg)
            guard !wBase.isEmpty, !genericTitles.contains(wBase) else { return false }
            return (wBase == eBase && ((!wTrunc && !eTrunc) || wBase.count >= 8)) || (wTrunc && wBase.count >= 8 && eBase.hasPrefix(wBase)) || (eTrunc && eBase.count >= 8 && wBase.hasPrefix(eBase))
        }
    }
    static func titlesMatchAny(windowTitle: String, candidates: [String]) -> Bool { candidates.contains { titlesMatch(windowTitle: windowTitle, expected: $0) } }
    static func hasLiveWaitInbox(session sid: String, configDir: String = defaultConfigDir) -> Bool {
        sessionAliases(for: sid, configDir: configDir).contains { id in
            guard let raw = try? String(contentsOfFile: (configDir as NSString).appendingPathComponent("wait-inbox-\(String(id.prefix(64))).pid"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines),
                  let pid = pid_t(raw), pid > 1 else { return false }
            return kill(pid, 0) == 0 || errno == EPERM
        }
    }
    static func isLiveHookActive(session sid: String, home: String = NSHomeDirectory(), configDir: String = defaultConfigDir, nowSec: TimeInterval = Date().timeIntervalSince1970) -> Bool {
        let sessions = (FileManager.default.contents(atPath: (configDir as NSString).appendingPathComponent("hook-state.json")).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] })?["sessions"] as? [String: [String: Any]]
        return sessionAliases(for: sid, configDir: configDir).contains { id in
            if summaryDbRow(for: id, home: home)?.status == "CASCADE_RUN_STATUS_RUNNING" { return true }
            if let at = (sessions?[id]?["at"] as? NSNumber)?.doubleValue, at > 0, nowSec - at <= 45 { return true }
            return [".gemini/antigravity/brain/\(id)/.system_generated/logs/transcript.jsonl", ".gemini/antigravity-cli/brain/\(id)/.system_generated/logs/transcript.jsonl"].contains { rel in
                (try? FileManager.default.attributesOfItem(atPath: (home as NSString).appendingPathComponent(rel))[.modificationDate] as? Date).map { nowSec - $0.timeIntervalSince1970 <= 60 } == true
            }
        }
    }
    static func shouldSkipWindowSwitch(session sid: String, agentRole: String = "external", home: String = NSHomeDirectory(), configDir: String = defaultConfigDir, nowSec: TimeInterval = Date().timeIntervalSince1970) -> Bool {
        (!agentRole.isEmpty && agentRole != "external") || hasLiveWaitInbox(session: sid, configDir: configDir) || isLiveHookActive(session: sid, home: home, configDir: configDir, nowSec: nowSec)
    }
    private static func hasOnScreenWindow(pid: pid_t) -> Bool {
        let check: (CGWindowListOption) -> Bool = { opts in
            ((CGWindowListCopyWindowInfo([opts, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]]) ?? []).contains { w in
                (w[kCGWindowOwnerPID as String] as? Int32) == pid && ((w[kCGWindowLayer as String] as? Int) ?? 1) == 0 && ((w[kCGWindowBounds as String] as? [String: Any]).map { ((($0["Width"] as? NSNumber)?.doubleValue ?? 0) >= 200) && ((($0["Height"] as? NSNumber)?.doubleValue ?? 0) >= 150) } ?? false)
            }
        }
        return check(.optionOnScreenOnly) || check(.optionAll)
    }
    private static func tryBackgroundAXDeliver(in win: AXUIElement, sid: String, text: String) -> Bool {
        guard let input = findPromptInput(in: win), axStr(input, kAXValueAttribute).isEmpty else { return false }
        var settable: DarwinBoolean = false
        guard AXUIElementIsAttributeSettable(input, kAXValueAttribute as CFString, &settable) == .success && settable.boolValue else { return false }
        let before = activitySnapshot(for: sid)
        guard AXUIElementSetAttributeValue(input, kAXValueAttribute as CFString, text as CFTypeRef) == .success else { return false }
        if findSendButton(in: win).map({ AXUIElementPerformAction($0, kAXPressAction as CFString) == .success }) != true { _ = AXUIElementPerformAction(input, kAXConfirmAction as CFString) }
        for _ in 0..<5 { Thread.sleep(forTimeInterval: 0.08); if didAdvance(from: before, to: activitySnapshot(for: sid), sid: sid, sentText: text) { return true } }
        if axStr(input, kAXValueAttribute) == text.trimmingCharacters(in: .whitespacesAndNewlines) { _ = AXUIElementSetAttributeValue(input, kAXValueAttribute as CFString, "" as CFTypeRef) }
        return false
    }
    static func deliverPrompt(agentName: String, text: String, fallbackTitles: [String] = [], agentRole: String = "external") -> Bool {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, let sid = desktopSessionId(from: agentName) else { return false }
        if shouldSkipWindowSwitch(session: sid, agentRole: agentRole) { if agentRole.isEmpty || agentRole == "external" { markInboxDirty(agentName: agentName) }; return false }
        let cands = candidateTitles(for: sid, fallbackTitles: fallbackTitles)
        guard !cands.isEmpty, AXIsProcessTrusted(), let agy = NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.antigravity").first(where: { !$0.isTerminated && !$0.isHidden }), hasOnScreenWindow(pid: agy.processIdentifier) else { return false }
        let appEl = AXUIElementCreateApplication(agy.processIdentifier)
        AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
        let matchWin = { allWindows(appEl).first(where: { windowMatches($0, candidates: cands) }) }
        var directWin = matchWin(), sidebarWin = directWin == nil ? frontWindow(appEl) : nil
        if directWin == nil && sidebarWin.flatMap({ findSidebarItem(in: $0, candidates: cands) }) == nil { Thread.sleep(forTimeInterval: 0.1); directWin = matchWin(); sidebarWin = directWin == nil ? frontWindow(appEl) : nil }
        if let dw = directWin, tryBackgroundAXDeliver(in: dw, sid: sid, text: text) { return true }
        guard directWin != nil || sidebarWin.flatMap({ findSidebarItem(in: $0, candidates: cands) }) != nil else { return false }
        let prevApp = NSWorkspace.shared.frontmostApplication
        let abort: () -> Bool = { if let p = prevApp, !p.isTerminated, p.processIdentifier != agy.processIdentifier { p.activate(options: [.activateAllWindows]) }; return false }
        agy.activate(options: [.activateAllWindows])
        if let w = directWin ?? sidebarWin { _ = AXUIElementPerformAction(w, kAXRaiseAction as CFString) }
        Thread.sleep(forTimeInterval: 0.08)
        var targetWin = matchWin()
        if targetWin == nil, let fw = frontWindow(appEl), let item = findSidebarItem(in: fw, candidates: cands), pressElement(item) {
            for _ in 0..<8 { Thread.sleep(forTimeInterval: 0.08); if let w = frontWindow(appEl), windowMatches(w, candidates: cands) { targetWin = w; break } }
        }
        guard let win = targetWin else { return abort() }
        var input = findPromptInput(in: win); if input == nil { Thread.sleep(forTimeInterval: 0.12); input = findPromptInput(in: win) }
        guard let input else { return abort() }
        AXUIElementSetAttributeValue(input, kAXFocusedAttribute as CFString, kCFBooleanTrue); _ = AXUIElementPerformAction(input, kAXPressAction as CFString); Thread.sleep(forTimeInterval: 0.04)
        guard let curWin = frontWindow(appEl), windowMatches(curWin, candidates: cands), NSWorkspace.shared.frontmostApplication?.processIdentifier == agy.processIdentifier else { return abort() }
        let before = activitySnapshot(for: sid); var savedClip: String?; var writtenCount = 0
        DispatchQueue.main.sync { let pb = NSPasteboard.general; savedClip = pb.string(forType: .string); pb.clearContents(); pb.setString(text, forType: .string); writtenCount = pb.changeCount }
        postKey(9, flags: .maskCommand); Thread.sleep(forTimeInterval: 0.06); postKey(36)
        var accepted = false; for _ in 0..<10 { Thread.sleep(forTimeInterval: 0.08); if didAdvance(from: before, to: activitySnapshot(for: sid), sid: sid, sentText: text) { accepted = true; break } }
        DispatchQueue.main.sync { let pb = NSPasteboard.general; if pb.changeCount == writtenCount { pb.clearContents(); if let savedClip { pb.setString(savedClip, forType: .string) } } }
        if let p = prevApp, !p.isTerminated, p.processIdentifier != agy.processIdentifier { p.activate(options: [.activateAllWindows]) }
        return accepted
    }
    private static func norm(_ s: String) -> String { s.split(whereSeparator: { $0.isWhitespace || $0.isNewline }).joined(separator: " ").lowercased() }
    private static func stripEllipsis(_ s: String) -> (String, Bool) { s.hasSuffix("...") ? (String(s.dropLast(3)).trimmingCharacters(in: .whitespaces), true) : s.hasSuffix("…") ? (String(s.dropLast(1)).trimmingCharacters(in: .whitespaces), true) : (s, false) }
    private static func axAttr(_ el: AXUIElement, _ attr: String) -> AnyObject? { var r: CFTypeRef?; return AXUIElementCopyAttributeValue(el, attr as CFString, &r) == .success ? r : nil }
    private static func axEl(_ el: AXUIElement, _ attr: String) -> AXUIElement? { guard let r = axAttr(el, attr), CFGetTypeID(r) == AXUIElementGetTypeID() else { return nil }; return (r as! AXUIElement) }
    private static func axStr(_ el: AXUIElement, _ attr: String) -> String { (axAttr(el, attr) as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "" }
    private static func axPt(_ el: AXUIElement) -> CGPoint { guard let r = axAttr(el, kAXPositionAttribute), CFGetTypeID(r) == AXValueGetTypeID() else { return .zero }; var pt = CGPoint.zero; return AXValueGetValue(r as! AXValue, .cgPoint, &pt) ? pt : .zero }
    private static func allWindows(_ appEl: AXUIElement) -> [AXUIElement] { (axAttr(appEl, kAXWindowsAttribute) as? [AXUIElement]) ?? [] }
    private static func frontWindow(_ appEl: AXUIElement) -> AXUIElement? { axEl(appEl, kAXFocusedWindowAttribute) ?? axEl(appEl, kAXMainWindowAttribute) ?? allWindows(appEl).first }
    private static func walkAX(_ root: AXUIElement, maxDepth: Int, maxNodes: Int, reverseKids: Bool = false, visit: (AXUIElement) -> Bool) {
        var q: [(AXUIElement, Int)] = [(root, 0)], i = 0
        while i < q.count && i < maxNodes {
            let (el, d) = q[i]; i += 1; if visit(el) { return }
            if d < maxDepth, let kids = axAttr(el, kAXChildrenAttribute) as? [AXUIElement] { for k in (reverseKids ? Array(kids.reversed()) : kids) where q.count < maxNodes { q.append((k, d + 1)) } }
        }
    }
    private static func windowMatches(_ win: AXUIElement, candidates: [String]) -> Bool {
        if titlesMatchAny(windowTitle: axStr(win, kAXTitleAttribute), candidates: candidates) { return true }
        let origin = axPt(win); var hit = false
        walkAX(win, maxDepth: 14, maxNodes: 600) { el in
            let r = axStr(el, kAXRoleAttribute), pt = axPt(el)
            guard (r == "AXHeading" || r == "AXStaticText" || r == "AXButton"), pt.x >= origin.x + 200, pt.y <= origin.y + 140 else { return false }
            if [axStr(el, kAXTitleAttribute), axStr(el, kAXValueAttribute), axStr(el, kAXDescriptionAttribute)].contains(where: { titlesMatchAny(windowTitle: $0, candidates: candidates) }) { hit = true; return true }
            return false
        }
        return hit
    }
    private static func findSidebarItem(in win: AXUIElement, candidates: [String]) -> AXUIElement? {
        let roles: Set<String> = ["AXButton", "AXStaticText", "AXRow", "AXGroup", "AXLink", "AXTab", "AXCell"], origin = axPt(win); var found: AXUIElement?
        walkAX(win, maxDepth: 16, maxNodes: 900) { el in
            let r = axStr(el, kAXRoleAttribute), pt = axPt(el)
            guard roles.contains(r), (r == "AXTab" || pt.x <= origin.x + 380 || pt.y <= origin.y + 100) else { return false }
            if [axStr(el, kAXTitleAttribute), axStr(el, kAXDescriptionAttribute), axStr(el, kAXValueAttribute)].contains(where: { titlesMatchAny(windowTitle: $0, candidates: candidates) }) { found = el; return true }
            return false
        }
        return found
    }
    private static func pressElement(_ el: AXUIElement) -> Bool { var cur: AXUIElement? = el; for _ in 0..<5 { guard let c = cur else { return false }; if AXUIElementPerformAction(c, kAXPressAction as CFString) == .success { return true }; cur = axEl(c, kAXParentAttribute) }; return false }
    private static func findPromptInput(in win: AXUIElement) -> AXUIElement? {
        var ask: [(AXUIElement, CGFloat)] = [], areas: [(AXUIElement, CGFloat)] = []
        walkAX(win, maxDepth: 28, maxNodes: 3000, reverseKids: true) { el in
            let r = axStr(el, kAXRoleAttribute), ed = (axAttr(el, "AXEditable") as? Bool) == true, rd = axStr(el, kAXRoleDescriptionAttribute).lowercased()
            guard (r == "AXTextArea" || r == "AXTextField" || (r == "AXGroup" && (ed || rd.contains("text")))), (axAttr(el, kAXEnabledAttribute) as? Bool) != false, (axAttr(el, "AXEditable") as? Bool) != false else { return false }
            let y = axPt(el).y, hint = "\(axStr(el, "AXPlaceholderValue")) \(axStr(el, kAXDescriptionAttribute)) \(axStr(el, kAXTitleAttribute))".lowercased()
            if ["ask", "message", "follow", "reply", "prompt"].contains(where: { hint.contains($0) }) { ask.append((el, y)) }
            else if r == "AXTextArea" || ed { var s: DarwinBoolean = false; if ed || (AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &s) == .success && s.boolValue) { areas.append((el, y)) } }
            return false
        }
        return (ask.max(by: { $0.1 < $1.1 }) ?? areas.max(by: { $0.1 < $1.1 }))?.0
    }
    private static func findSendButton(in win: AXUIElement) -> AXUIElement? {
        var hits: [(AXUIElement, CGFloat)] = []
        walkAX(win, maxDepth: 28, maxNodes: 2500, reverseKids: true) { el in
            guard axStr(el, kAXRoleAttribute) == "AXButton", (axAttr(el, kAXEnabledAttribute) as? Bool) != false else { return false }
            let lbl = "\(axStr(el, kAXTitleAttribute)) \(axStr(el, kAXDescriptionAttribute))".lowercased()
            if ["send", "submit"].contains(where: { lbl.contains($0) }) && !lbl.contains("cancel") && !lbl.contains("stop") { hits.append((el, axPt(el).y)) }
            return false
        }
        return hits.max(by: { $0.1 < $1.1 })?.0
    }
    private static func postKey(_ code: CGKeyCode, flags: CGEventFlags = []) {
        guard let d = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true), let u = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false) else { return }
        d.flags = flags; u.flags = flags; d.post(tap: .cghidEventTap); Thread.sleep(forTimeInterval: 0.015); u.post(tap: .cghidEventTap)
    }
}
