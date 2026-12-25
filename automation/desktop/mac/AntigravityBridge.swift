import AppKit
import ApplicationServices

enum AntigravityBridge {
    private static let genericTitles: Set<String> = ["antigravity", "google antigravity", "untitled", "new conversation", "conversation", "hive", "chat", "agent"]
    private static let defaultTitlesPath = (NSHomeDirectory() as NSString).appendingPathComponent(".config/hive/agy-desktop-titles.json")

    static func desktopSessionId(from agentName: String, home: String = NSHomeDirectory()) -> String? {
        guard agentName.hasPrefix("antigravity:") else { return nil }
        let sid = String(agentName.dropFirst(12)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sid.isEmpty, !sid.contains("/"), !sid.contains(".."), sid.rangeOfCharacter(from: .whitespacesAndNewlines) == nil else { return nil }
        var isDir: ObjCBool = false
        let dir = (home as NSString).appendingPathComponent(".gemini/antigravity/brain/\(sid)")
        return FileManager.default.fileExists(atPath: dir, isDirectory: &isDir) && isDir.boolValue ? sid : nil
    }

    static func cachedTitle(for sid: String, mapPath: String = defaultTitlesPath) -> String? {
        let key = sid.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty, let data = FileManager.default.contents(atPath: mapPath),
              let dict = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let title = ((dict[key] as? [String: Any])?["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !title.isEmpty else { return nil }
        return title
    }

    static func titlesMatch(windowTitle: String, expected: String) -> Bool {
        let (eBase, eTrunc) = stripEllipsis(norm(expected)), wNorm = norm(windowTitle)
        guard !eBase.isEmpty, !wNorm.isEmpty, !genericTitles.contains(eBase), (eTrunc ? eBase.count >= 10 : eBase.count >= 3) else { return false }
        var segs = [wNorm]
        for sep in [" — ", " – ", " - ", " | "] where wNorm.contains(sep) { segs.append(contentsOf: wNorm.components(separatedBy: sep).map(norm)) }
        return segs.contains { seg in
            let (wBase, wTrunc) = stripEllipsis(seg)
            guard !wBase.isEmpty, !genericTitles.contains(wBase) else { return false }
            return (wBase == eBase && ((!wTrunc && !eTrunc) || wBase.count >= 10))
                || (wTrunc && wBase.count >= 10 && eBase.hasPrefix(wBase))
                || (eTrunc && eBase.count >= 10 && wBase.hasPrefix(eBase))
        }
    }

    private static func hasOnScreenWindow(pid: pid_t) -> Bool {
        guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else { return false }
        return list.contains { ($0[kCGWindowOwnerPID as String] as? Int32) == pid && (($0[kCGWindowLayer as String] as? Int) ?? 1) == 0 }
    }

    static func deliverPrompt(agentName: String, text: String, fallbackTitle: String) -> Bool {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, let sid = desktopSessionId(from: agentName) else { return false }
        let expected = cachedTitle(for: sid) ?? fallbackTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !expected.isEmpty, titlesMatch(windowTitle: expected, expected: expected), AXIsProcessTrusted(),
              let agy = NSRunningApplication.runningApplications(withBundleIdentifier: "com.google.antigravity").first(where: { !$0.isTerminated }),
              hasOnScreenWindow(pid: agy.processIdentifier) else { return false }
        let appEl = AXUIElementCreateApplication(agy.processIdentifier)
        AXUIElementSetAttributeValue(appEl, "AXManualAccessibility" as CFString, kCFBooleanTrue)
        // Only focus Antigravity if the exact matching conversation window is already open on the current Space (never swipe Spaces or hijack focus).
        guard let preWin = allWindows(appEl).first(where: { titlesMatch(windowTitle: axStr($0, kAXTitleAttribute), expected: expected) }) else { return false }
        let prevApp = NSWorkspace.shared.frontmostApplication
        let abort: () -> Bool = {
            if let p = prevApp, !p.isTerminated, p.processIdentifier != agy.processIdentifier { p.activate(options: [.activateAllWindows]) }
            return false
        }
        agy.activate(options: [.activateAllWindows])
        _ = AXUIElementPerformAction(preWin, kAXRaiseAction as CFString)
        Thread.sleep(forTimeInterval: 0.08)

        guard let win = allWindows(appEl).first(where: { titlesMatch(windowTitle: axStr($0, kAXTitleAttribute), expected: expected) }),
              let input = findPromptInput(in: win) else { return abort() }
        AXUIElementSetAttributeValue(input, kAXFocusedAttribute as CFString, kCFBooleanTrue)
        _ = AXUIElementPerformAction(input, kAXPressAction as CFString)
        Thread.sleep(forTimeInterval: 0.04)
        guard let curWin = frontWindow(appEl), titlesMatch(windowTitle: axStr(curWin, kAXTitleAttribute), expected: expected),
              NSWorkspace.shared.frontmostApplication?.processIdentifier == agy.processIdentifier else { return abort() }

        var savedClip: String?; var writtenCount = 0
        DispatchQueue.main.sync {
            let pb = NSPasteboard.general
            savedClip = pb.string(forType: .string); pb.clearContents(); pb.setString(text, forType: .string); writtenCount = pb.changeCount
        }
        postKey(9, flags: .maskCommand); Thread.sleep(forTimeInterval: 0.06)
        postKey(36); Thread.sleep(forTimeInterval: 0.14)
        DispatchQueue.main.sync {
            let pb = NSPasteboard.general
            if pb.changeCount == writtenCount { pb.clearContents(); if let savedClip { pb.setString(savedClip, forType: .string) } }
        }
        if let p = prevApp, !p.isTerminated, p.bundleIdentifier == Bundle.main.bundleIdentifier { p.activate(options: [.activateAllWindows]) }
        return true
    }

    private static func norm(_ s: String) -> String { s.split(whereSeparator: { $0.isWhitespace || $0.isNewline }).joined(separator: " ").lowercased() }
    private static func stripEllipsis(_ s: String) -> (String, Bool) {
        if s.hasSuffix("...") { return (String(s.dropLast(3)).trimmingCharacters(in: .whitespaces), true) }
        if s.hasSuffix("…") { return (String(s.dropLast(1)).trimmingCharacters(in: .whitespaces), true) }
        return (s, false)
    }
    private static func axAttr(_ el: AXUIElement, _ attr: String) -> AnyObject? { var r: CFTypeRef?; return AXUIElementCopyAttributeValue(el, attr as CFString, &r) == .success ? r : nil }
    private static func axEl(_ el: AXUIElement, _ attr: String) -> AXUIElement? { guard let r = axAttr(el, attr), CFGetTypeID(r) == AXUIElementGetTypeID() else { return nil }; return (r as! AXUIElement) }
    private static func axStr(_ el: AXUIElement, _ attr: String) -> String { (axAttr(el, attr) as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "" }
    private static func axY(_ el: AXUIElement) -> CGFloat { guard let r = axAttr(el, kAXPositionAttribute), CFGetTypeID(r) == AXValueGetTypeID() else { return 0 }; var pt = CGPoint.zero; return AXValueGetValue(r as! AXValue, .cgPoint, &pt) ? pt.y : 0 }
    private static func allWindows(_ appEl: AXUIElement) -> [AXUIElement] { (axAttr(appEl, kAXWindowsAttribute) as? [AXUIElement]) ?? [] }
    private static func frontWindow(_ appEl: AXUIElement) -> AXUIElement? { axEl(appEl, kAXFocusedWindowAttribute) ?? axEl(appEl, kAXMainWindowAttribute) ?? allWindows(appEl).first }
    private static func walkAX(_ root: AXUIElement, maxDepth: Int, maxNodes: Int, visit: (AXUIElement) -> Bool) {
        var q: [(AXUIElement, Int)] = [(root, 0)], i = 0
        while i < q.count && i < maxNodes {
            let (el, d) = q[i]; i += 1
            if visit(el) { return }
            if d < maxDepth, let kids = axAttr(el, kAXChildrenAttribute) as? [AXUIElement] { for k in kids where q.count < maxNodes { q.append((k, d + 1)) } }
        }
    }
    private static func findPromptInput(in win: AXUIElement) -> AXUIElement? {
        var ask: [(AXUIElement, CGFloat)] = [], areas: [(AXUIElement, CGFloat)] = []
        walkAX(win, maxDepth: 18, maxNodes: 900) { el in
            let role = axStr(el, kAXRoleAttribute)
            guard (role == "AXTextArea" || role == "AXTextField"), (axAttr(el, kAXEnabledAttribute) as? Bool) != false, (axAttr(el, "AXEditable") as? Bool) != false else { return false }
            let hint = "\(axStr(el, "AXPlaceholderValue")) \(axStr(el, kAXDescriptionAttribute)) \(axStr(el, kAXTitleAttribute))".lowercased()
            if hint.contains("ask") { ask.append((el, axY(el))) }
            else if role == "AXTextArea" { var s: DarwinBoolean = false; if AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &s) == .success && s.boolValue { areas.append((el, axY(el))) } }
            return false
        }
        return (ask.max(by: { $0.1 < $1.1 }) ?? areas.max(by: { $0.1 < $1.1 }))?.0
    }
    private static func postKey(_ code: CGKeyCode, flags: CGEventFlags = []) {
        guard let d = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true), let u = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false) else { return }
        d.flags = flags; u.flags = flags; d.post(tap: .cghidEventTap); Thread.sleep(forTimeInterval: 0.015); u.post(tap: .cghidEventTap)
    }
}
