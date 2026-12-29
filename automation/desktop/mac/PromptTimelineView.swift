import AppKit; import Foundation; import SwiftUI

struct PromptTraceSummary: Equatable {
    let steps, subagents, thinking: Int; let thinkingDurationMs: Int64; let hasTrace: Bool
    init(steps: Int, subagents: Int, thinking: Int, thinkingDurationMs: Int64 = 0, hasTrace: Bool) {
        self.steps = steps; self.subagents = subagents; self.thinking = thinking; self.thinkingDurationMs = thinkingDurationMs; self.hasTrace = hasTrace
    }
    static let empty = PromptTraceSummary(steps: 0, subagents: 0, thinking: 0, thinkingDurationMs: 0, hasTrace: false)
    static func parse(_ raw: Any?) -> PromptTraceSummary {
        guard let d = raw as? [String: Any] else { return .empty }
        let st = (d["steps"] as? NSNumber)?.intValue ?? 0, su = (d["subagents"] as? NSNumber)?.intValue ?? 0, th = (d["thinking"] as? NSNumber)?.intValue ?? 0
        let dur = max(Int64(0), (d["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0)
        return PromptTraceSummary(steps: st, subagents: su, thinking: th, thinkingDurationMs: dur, hasTrace: (d["has_trace"] as? Bool) ?? (st > 0 || su > 0 || th > 0))
    }
    func label(isLive: Bool) -> String {
        let thLbl = thinkingDurationMs > 0 ? TraceCraftHelpers.formatThoughtSummary(durationMs: thinkingDurationMs, live: isLive, defaultLabel: "Thinking") : "\(thinking) \(thinking == 1 ? "thought" : "thoughts")"
        let p = [steps > 0 ? "\(steps) \(steps == 1 ? "step" : "steps")" : "", subagents > 0 ? "\(subagents) \(subagents == 1 ? "subagent" : "subagents")" : "", (thinking > 0 && steps == 0 && subagents == 0) ? thLbl : ""].filter { !$0.isEmpty }
        let h = isLive ? "Live trace" : "Trace"; return p.isEmpty ? h : "\(h) (\(p.joined(separator: ", ")))"
    }
}

struct PromptTimelineAttachment: Identifiable, Equatable {
    let id, name, path: String
    var isImage: Bool { Self.isImagePath(path) || Self.isImagePath(name) }
    private static func isHiveIdPrefixedLeaf(_ raw: String) -> Bool {
        let leaf = raw.drop(while: { $0 == "/" })
        guard !leaf.isEmpty, !leaf.contains("/"), !leaf.contains("\\") else { return false }
        let digits = leaf.prefix(while: { $0.isASCII && $0.isNumber })
        guard !digits.isEmpty else { return false }
        let after = leaf.dropFirst(digits.count)
        return after.first == "-" && after.count > 1
    }
    static func normalizePath(_ raw: String) -> String {
        let p = raw.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "<>\"'"))
        if p.isEmpty { return "" }
        if p.hasPrefix("/api/files/") || p.hasPrefix("http://") || p.hasPrefix("https://") { return p }
        if p.hasPrefix("api/files/") {
            let rest = p.dropFirst("api/files/".count).drop(while: { $0 == "/" })
            if !rest.isEmpty { return "/api/files/" + rest }
        }
        let norm = p.replacingOccurrences(of: "\\", with: "/")
        if norm.hasPrefix("/var/lib/hive/files/") {
            let rest = norm.dropFirst("/var/lib/hive/files/".count).drop(while: { $0 == "/" })
            if !rest.isEmpty { return "/api/files/" + rest }
        }
        if norm.hasPrefix("var/lib/hive/files/") {
            let rest = norm.dropFirst("var/lib/hive/files/".count).drop(while: { $0 == "/" })
            if !rest.isEmpty { return "/api/files/" + rest }
        }
        if let r = norm.range(of: "/.config/hive/attachments/") {
            let rest = norm[r.upperBound...].drop(while: { $0 == "/" })
            if !rest.isEmpty { return "/api/files/" + rest }
        }
        if norm.hasPrefix(".config/hive/attachments/") {
            let rest = norm.dropFirst(".config/hive/attachments/".count).drop(while: { $0 == "/" })
            if !rest.isEmpty { return "/api/files/" + rest }
        }
        let rel = norm.hasPrefix("./") ? String(norm.dropFirst(2)) : norm
        for prefix in ["attachments/", "files/"] where rel.hasPrefix(prefix) {
            let rest = String(rel.dropFirst(prefix.count))
            if isHiveIdPrefixedLeaf(rest) { return "/api/files/" + rest.drop(while: { $0 == "/" }) }
        }
        return p
    }
    static func isImagePath(_ raw: String) -> Bool {
        let c = String((raw.split(separator: "?", maxSplits: 1).first ?? raw[...]).split(separator: "#", maxSplits: 1).first ?? "").lowercased()
        return [".png", ".jpg", ".jpeg", ".webp", ".gif", ".heic", ".svg"].contains { c.hasSuffix($0) }
    }
    static func parseList(_ raw: Any?) -> [PromptTimelineAttachment] {
        (raw as? [Any] ?? []).enumerated().compactMap { i, el in
            if let p = el as? String { let np = normalizePath(p); guard !np.isEmpty else { return nil }; let nm = (np as NSString).lastPathComponent; return .init(id: "\(i):\(np)", name: nm.isEmpty ? np : nm, path: np) }
            guard let d = el as? [String: Any] else { return nil }
            let rawPath: String = (d["path"] as? String) ?? (d["url"] as? String) ?? ""
            let np: String = normalizePath(rawPath)
            let rawName: String = (d["name"] as? String) ?? (d["title"] as? String) ?? ""
            let nm: String = rawName.trimmingCharacters(in: .whitespacesAndNewlines)
            let leaf: String = (np as NSString).lastPathComponent
            let lbl: String = !nm.isEmpty ? nm : (leaf.isEmpty ? np : leaf)
            guard !lbl.isEmpty || !np.isEmpty else { return nil }
            let resolvedPath: String = np.isEmpty ? lbl : np
            return PromptTimelineAttachment(id: "\(i):\(resolvedPath)", name: lbl, path: resolvedPath)
        }
    }
}

struct PromptTimelineTask: Identifiable, Equatable {
    let id: Int; let title, status: String; let updated: Int64; let unread: Bool; let activeSubagentId, activeSubagentName: String
    static func parse(_ d: [String: Any]) -> PromptTimelineTask? {
        let tid: Int = (d["id"] as? NSNumber)?.intValue ?? 0; guard tid > 0 else { return nil }
        let title: String = d["title"] as? String ?? ""
        let status: String = (d["status"] as? String ?? "").lowercased()
        let updated: Int64 = (d["updated"] as? NSNumber)?.int64Value ?? 0
        let unreadNum: Int = (d["unread"] as? NSNumber)?.intValue ?? 0
        let unread: Bool = (d["unread"] as? Bool) ?? (unreadNum != 0)
        let subIdStr: String? = d["active_subagent_id"] as? String
        let subIdNum: String = (d["active_subagent_id"] as? NSNumber)?.stringValue ?? ""
        let activeSubagentId: String = subIdStr ?? subIdNum
        let activeSubagentName: String = d["active_subagent_name"] as? String ?? ""
        return PromptTimelineTask(id: tid, title: title, status: status, updated: updated, unread: unread, activeSubagentId: activeSubagentId, activeSubagentName: activeSubagentName)
    }
}

struct PromptTimelineReply: Identifiable, Equatable {
    let id: String; let at: Int64; let text: String
    static func parseList(_ raw: Any?) -> [PromptTimelineReply] {
        let rows: [[String: Any]] = raw as? [[String: Any]] ?? []
        return rows.enumerated().compactMap { idx, d in
            let txt: String = (d["text"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines); guard !txt.isEmpty else { return nil }
            let ridStr: String? = (d["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let ridFallback: String = (d["id"] as? NSNumber)?.stringValue ?? "r-\(idx)"
            let rid: String = ridStr ?? ridFallback
            let at: Int64 = (d["at"] as? NSNumber)?.int64Value ?? 0
            return PromptTimelineReply(id: rid.isEmpty ? "r-\(idx)" : rid, at: at, text: txt)
        }
    }
}

struct PromptTimelineItem: Identifiable, Equatable {
    let id: String; let at: Int64; let text, who, senderName, senderProject: String; let senderTaskId: Int
    let followupTaskId: Int; let followupTaskTitle: String
    let attachments: [PromptTimelineAttachment]; let tasks: [PromptTimelineTask]; let replies: [PromptTimelineReply]; let traceSummary: PromptTraceSummary
    let isOptimistic: Bool; let clientMsgId: String; let existingServerIds: Set<String>
    var isHandoff: Bool { who == "handoff" }
    var numericId: Int64 { Int64(id.split(separator: ":").last.map(String.init) ?? id) ?? 0 }
    init(id: String, at: Int64, text: String, who: String, senderName: String, senderProject: String, senderTaskId: Int, followupTaskId: Int = 0, followupTaskTitle: String = "", attachments: [PromptTimelineAttachment], tasks: [PromptTimelineTask], replies: [PromptTimelineReply] = [], traceSummary: PromptTraceSummary, isOptimistic: Bool = false, clientMsgId: String = "", existingServerIds: Set<String> = []) {
        self.id = id; self.at = at; self.text = text; self.who = who; self.senderName = senderName; self.senderProject = senderProject; self.senderTaskId = senderTaskId
        self.followupTaskId = followupTaskId; self.followupTaskTitle = followupTaskTitle; self.attachments = attachments; self.tasks = tasks; self.replies = replies; self.traceSummary = traceSummary
        self.isOptimistic = isOptimistic; self.clientMsgId = clientMsgId; self.existingServerIds = existingServerIds
    }
    static func parse(_ d: [String: Any]) -> PromptTimelineItem? {
        let pidStr: String? = (d["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let pidFallback: String = (d["id"] as? NSNumber)?.stringValue ?? ""
        let pid: String = pidStr ?? pidFallback; guard !pid.isEmpty else { return nil }
        let at: Int64 = (d["at"] as? NSNumber)?.int64Value ?? 0
        let text: String = d["text"] as? String ?? ""
        let who: String = (d["who"] as? String ?? "owner").lowercased()
        let senderName: String = d["sender_name"] as? String ?? ""
        let senderProject: String = d["sender_project"] as? String ?? ""
        let senderTaskId: Int = (d["sender_task_id"] as? NSNumber)?.intValue ?? 0
        let followupTaskId: Int = (d["followup_task_id"] as? NSNumber)?.intValue ?? 0
        let followupTaskTitle: String = d["followup_task_title"] as? String ?? ""
        let attachments: [PromptTimelineAttachment] = PromptTimelineAttachment.parseList(d["attachments"])
        let rawTasks: [[String: Any]] = d["tasks"] as? [[String: Any]] ?? []
        let tasks: [PromptTimelineTask] = rawTasks.compactMap(PromptTimelineTask.parse)
        let replies: [PromptTimelineReply] = PromptTimelineReply.parseList(d["replies"])
        let traceSummary: PromptTraceSummary = PromptTraceSummary.parse(d["trace_summary"])
        return PromptTimelineItem(id: pid, at: at, text: text, who: who, senderName: senderName, senderProject: senderProject, senderTaskId: senderTaskId, followupTaskId: followupTaskId, followupTaskTitle: followupTaskTitle, attachments: attachments, tasks: tasks, replies: replies, traceSummary: traceSummary)
    }

    private static let inlineImageRe = try? NSRegularExpression(pattern: #"!\[([^\]]*)\]\(([^)]+)\)"#)
    private static let imgTagRe = try? NSRegularExpression(pattern: #"^\[Image\s+\d+:[^\]]*\]$"#, options: [.caseInsensitive])
    private static let fileTagRe = try? NSRegularExpression(pattern: #"^\[File:\s*[^\]]+\]$"#, options: [.caseInsensitive])

    static func dedupeClarificationText(_ raw: String) -> String {
        let normRaw = raw.replacingOccurrences(of: "\r\n", with: "\n")
        guard normRaw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("clarification selected:") else { return raw }
        let lines = normRaw.components(separatedBy: "\n")
        guard lines.count > 1 else { return raw }
        let norm: (String) -> String = { $0.trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "-•*–— ")).lowercased() }
        var seen: Set<String> = [], out: [String] = []
        for (i, line) in lines.enumerated() {
            if i == 0 {
                let first = line.trimmingCharacters(in: .whitespaces), after = String(first.dropFirst(23)).trimmingCharacters(in: .whitespaces)
                if !after.isEmpty { let k = norm(after); if !k.isEmpty { seen.insert(k) }; out.append("Clarification selected: \(after.trimmingCharacters(in: CharacterSet(charactersIn: "-•*–— ")))") }
                else { out.append(first) }
                continue
            }
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.isEmpty { if out.last?.isEmpty == false { out.append("") }; continue }
            let k = norm(t); if !k.isEmpty && !seen.insert(k).inserted { continue }
            out.append(line)
        }
        while out.last?.isEmpty == true { out.removeLast() }
        return out.joined(separator: "\n")
    }

    static func ownerInlineRaw(text: String, attachments: [PromptTimelineAttachment] = [], followupTaskId: Int = 0, followupTitle: String = "") -> String {
        let text = dedupeClarificationText(text)
        var blocks: [String] = []
        var quoteBuf: [String] = []
        var proseBuf: [String] = []
        var seenAtts: Set<String> = []
        var sawFollowupQuote = false
        let flushProse = {
            let s = proseBuf.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !s.isEmpty { blocks.append(s) }
            proseBuf.removeAll()
        }
        let flushQuote = {
            let s = quoteBuf.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !s.isEmpty { blocks.append(s) }
            quoteBuf.removeAll()
        }
        let recordAttKey: (String) -> String = { rawPath in
            let np = PromptTimelineAttachment.normalizePath(rawPath)
            let leaf = String(np.split(separator: "?", maxSplits: 1).first ?? np[...])
            let base = (leaf as NSString).lastPathComponent.lowercased()
            return base.isEmpty ? np.lowercased() : base
        }
        var extraMarkdownAtts: [PromptTimelineAttachment] = []
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        for line in lines {
            let t = line.trimmingCharacters(in: .whitespaces), low = t.lowercased()
            if t.hasPrefix("> ") || t == ">" {
                flushProse()
                if low.hasPrefix("> follow up on ") { sawFollowupQuote = true }
                quoteBuf.append(t)
                continue
            }
            flushQuote()
            if low.hasPrefix("attachment:") {
                flushProse()
                let np = PromptTimelineAttachment.normalizePath(String(t.dropFirst(11)))
                if !np.isEmpty {
                    seenAtts.insert(recordAttKey(np))
                    blocks.append("Attachment: \(np)")
                }
                continue
            }
            let nsLen = (t as NSString).length
            let isImgTag = imgTagRe?.firstMatch(in: t, range: NSRange(location: 0, length: nsLen)) != nil
            let isFileTag = fileTagRe?.firstMatch(in: t, range: NSRange(location: 0, length: nsLen)) != nil
            if isImgTag || isFileTag {
                flushProse()
                blocks.append(t)
                continue
            }
            var cur = line
            if let re = inlineImageRe {
                let ns = cur as NSString
                for m in re.matches(in: cur, range: NSRange(location: 0, length: ns.length)).reversed() {
                    let alt = ns.substring(with: m.range(at: 1)), url = ns.substring(with: m.range(at: 2)).trimmingCharacters(in: .whitespaces)
                    if url.hasPrefix("/api/files/") || url.contains("/var/lib/hive/files/") || url.contains("/.config/hive/attachments/") || PromptTimelineAttachment.isImagePath(url) {
                        let np = PromptTimelineAttachment.normalizePath(url)
                        if !np.isEmpty {
                            let idx = extraMarkdownAtts.count + 1
                            let lbl = alt.trimmingCharacters(in: .whitespacesAndNewlines)
                            let fallbackName = (np as NSString).lastPathComponent
                            extraMarkdownAtts.append(.init(id: "md:\(idx):\(np)", name: lbl.isEmpty ? fallbackName : lbl, path: np))
                            cur = (cur as NSString).replacingCharacters(in: m.range, with: "")
                        }
                    }
                }
            }
            let trimmedLine = cur.replacingOccurrences(of: #"\s+$"#, with: "", options: .regularExpression)
            if trimmedLine.isEmpty { flushProse() } else { proseBuf.append(trimmedLine) }
        }
        flushQuote(); flushProse()
        if followupTaskId > 0 && !followupTitle.isEmpty && !sawFollowupQuote {
            blocks.insert("> Follow up on “\(followupTitle)”", at: 0)
        }
        for att in attachments + extraMarkdownAtts {
            let np = PromptTimelineAttachment.normalizePath(att.path)
            guard !np.isEmpty else { continue }
            if seenAtts.insert(recordAttKey(np)).inserted {
                blocks.append("Attachment: \(np)")
            }
        }
        return blocks.joined(separator: "\n\n")
    }

    static func cleanContent(_ raw: String, existingAttachments: [PromptTimelineAttachment] = [], extractFollowup: Bool = true) -> (text: String, attachments: [PromptTimelineAttachment], followupTitle: String) {
        let raw = dedupeClarificationText(raw)
        var atts: [PromptTimelineAttachment] = [], seen: Set<String> = []
        func addAtt(_ rawPath: String, nameHint: String = "") {
            let np = PromptTimelineAttachment.normalizePath(rawPath); guard !np.isEmpty else { return }
            let leaf = String(np.split(separator: "?", maxSplits: 1).first ?? np[...]), key = (leaf as NSString).lastPathComponent.lowercased()
            guard seen.insert(key.isEmpty ? np.lowercased() : key).inserted else { return }
            let hint = nameHint.trimmingCharacters(in: .whitespacesAndNewlines), nm = !hint.isEmpty ? hint : ((np as NSString).lastPathComponent.isEmpty ? np : (np as NSString).lastPathComponent)
            atts.append(.init(id: "\(atts.count):\(np)", name: nm, path: np))
        }
        for a in existingAttachments { addAtt(a.path, nameHint: a.name) }
        var kept: [String] = [], imgTagIndices: Set<Int> = [], fuTitle = ""
        for line in raw.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n") {
            let t = line.trimmingCharacters(in: .whitespaces), low = t.lowercased()
            if extractFollowup && fuTitle.isEmpty, let rest = low.hasPrefix("> follow up on ") ? String(t.dropFirst(15)) : (low.hasPrefix("follow up on ") ? String(t.dropFirst(13)) : nil) {
                let clean = rest.trimmingCharacters(in: CharacterSet(charactersIn: "\"“”' ")); if !clean.isEmpty { fuTitle = clean; continue }
            }
            if low.hasPrefix("attachment:") { addAtt(String(t.dropFirst(11))); continue }
            if let re = imgTagRe, re.firstMatch(in: t, range: NSRange(location: 0, length: (t as NSString).length)) != nil { imgTagIndices.insert(kept.count); kept.append(t); continue }
            var cur = line
            if let re = inlineImageRe {
                let ns = cur as NSString
                for m in re.matches(in: cur, range: NSRange(location: 0, length: ns.length)).reversed() {
                    let alt = ns.substring(with: m.range(at: 1)), url = ns.substring(with: m.range(at: 2)).trimmingCharacters(in: .whitespaces)
                    if url.hasPrefix("/api/files/") || url.contains("/var/lib/hive/files/") || url.contains("/.config/hive/attachments/") || PromptTimelineAttachment.isImagePath(url) {
                        addAtt(url, nameHint: alt); cur = (cur as NSString).replacingCharacters(in: m.range, with: "")
                    }
                }
            }
            let trimmedLine = cur.replacingOccurrences(of: #"\s+$"#, with: "", options: .regularExpression)
            if !trimmedLine.isEmpty || kept.last?.isEmpty == false { kept.append(trimmedLine) }
        }
        if !atts.isEmpty && !imgTagIndices.isEmpty { kept = kept.enumerated().compactMap { imgTagIndices.contains($0.offset) ? nil : $0.element } }
        let paras = kept.joined(separator: "\n").components(separatedBy: "\n\n").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return (paras.joined(separator: "\n\n"), atts, fuTitle)
    }
}

struct PromptTimelineData: Equatable {
    let project: String; let taskId: Int; let hasMore: Bool; let nextBeforeAt: Int64; let prompts: [PromptTimelineItem]
    static func parse(_ r: [String: Any]) -> PromptTimelineData {
        let project: String = r["project"] as? String ?? ""
        let taskId: Int = (r["task_id"] as? NSNumber)?.intValue ?? 0
        let hasMore: Bool = (r["has_more"] as? Bool) ?? false
        let nextBeforeAt: Int64 = (r["next_before_at"] as? NSNumber)?.int64Value ?? 0
        let rawPrompts: [[String: Any]] = r["prompts"] as? [[String: Any]] ?? []
        let prompts: [PromptTimelineItem] = rawPrompts.compactMap(PromptTimelineItem.parse)
        return PromptTimelineData(project: project, taskId: taskId, hasMore: hasMore, nextBeforeAt: nextBeforeAt, prompts: prompts)
    }
    @MainActor static func synthesize(tasks: [TaskItem], allTasks: [TaskItem], subagents: [SubagentItem], projects: [ProjectItem]) -> [PromptTimelineItem] {
        let backed = CalmRailModel.activeSubagentTaskMap(allTasks: allTasks, subagents: subagents, projects: projects)
        let raw = tasks.filter { $0.status != "dropped" && !$0.isOwnerTask && !$0.isSubagentTask }, vis = CalmRailModel.filterVisibleSessionTasks(raw, allTasks: allTasks, subagents: subagents, projects: projects, backedMap: backed), list = vis.isEmpty ? raw : vis
        guard !list.isEmpty else { return [] }
        var order: [String] = [], buckets: [String: [TaskItem]] = [:]
        for t in list {
            let q = t.quote.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines)
            let k = !q.isEmpty ? "q:\(q.prefix(120).lowercased())" : (t.threadRootId > 0 ? "th:\(t.threadRootId)" : "t:\(t.id)")
            if buckets[k] == nil { order.append(k) }; buckets[k, default: []].append(t)
        }
        return order.compactMap { k -> PromptTimelineItem? in
            guard let g = buckets[k], !g.isEmpty else { return nil }
            let ord = g.sorted { let a = $0.at > 0 ? $0.at : $0.updated, b = $1.at > 0 ? $1.at : $1.updated; return (a, $0.id) < (b, $1.id) }
            let at: Int64 = ord.compactMap { let ts = $0.at > 0 ? $0.at : $0.updated; return ts > 0 ? ts : nil }.min() ?? 0
            let qTxt = ord.lazy.map { $0.quote.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty }
            let fallbackTxt = CalmRailModel.cleanTitle(ord[0].title.isEmpty ? ord[0].displayTitle : ord[0].title)
            let mapped = ord.map { t -> PromptTimelineTask in
                let b = CalmRailModel.activeBackingSubagentItem(for: t, backedMap: backed)
                return PromptTimelineTask(id: t.id, title: t.title.isEmpty ? t.displayTitle : t.title, status: t.status, updated: t.updated > 0 ? t.updated : t.at, unread: CalmRailModel.isTaskUnreadDone(t), activeSubagentId: b?.id ?? "", activeSubagentName: b?.name ?? "")
            }
            return PromptTimelineItem(id: "syn:\(k)", at: at, text: qTxt ?? (fallbackTxt.isEmpty ? "Prompt" : fallbackTxt), who: "owner", senderName: "", senderProject: "", senderTaskId: 0, attachments: [], tasks: mapped, traceSummary: .empty)
        }.sorted { ($0.at, $0.id) < ($1.at, $1.id) }
    }
}

struct PromptTraceStep: Identifiable, Equatable {
    let id, label, filePath, kind, output, status, durationText, diff: String; let added, removed: Int; let at: Int64
    var isRunning: Bool { ["working", "running", "inprogress", "in_progress"].contains(status) }
    var isFailed: Bool { ["failed", "error"].contains(status) }
    var hasOutput: Bool { !output.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    private static let fileActionRe = try? NSRegularExpression(pattern: #"^(?:read|edit|write|patch|create|update|open|view|modified|edited|wrote)\s+(.+)$"#, options: [.caseInsensitive])
    private static let fileWithExtRe = try? NSRegularExpression(pattern: #"^([^(\n]+\.[A-Za-z][A-Za-z0-9]{0,9}(?::\d+(?:-\d+)?(?::\d+)?|#L\d+(?:-L?\d+)?)?)(?=$|[\s,;:)\]])"#)
    private static func extractFilePath(fromActionLine raw: String) -> String {
        let line = raw.split(separator: "\n", maxSplits: 1).first.map(String.init)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !line.isEmpty, !line.hasPrefix("{"), let re = fileActionRe else { return "" }
        let lns = line as NSString
        guard let m = re.firstMatch(in: line, range: NSRange(location: 0, length: lns.length)), m.range(at: 1).location != NSNotFound else { return "" }
        var rest = lns.substring(with: m.range(at: 1)).trimmingCharacters(in: .whitespacesAndNewlines)
        if (rest.hasPrefix("\"") || rest.hasPrefix("'")), let q = rest.first, let end = rest.dropFirst().firstIndex(of: q) {
            rest = String(rest[rest.index(after: rest.startIndex)..<end])
        }
        func isValid(_ s: String) -> Bool {
            let c = s.trimmingCharacters(in: CharacterSet(charactersIn: "<>\"'.,;:)"))
            guard !c.isEmpty, !c.contains("://") else { return false }
            if c.hasPrefix("/api/files/") || c.hasPrefix("api/files/") { return true }
            let base = c.replacingOccurrences(of: #"(?::\d+(?:-\d+)?(?::\d+)?|#L\d+(?:-L?\d+)?)$"#, with: "", options: .regularExpression)
            let ext = ((base as NSString).lastPathComponent as NSString).pathExtension.lowercased()
            return FileMentionLinker.isValidExtension(ext)
        }
        let full = rest.trimmingCharacters(in: CharacterSet(charactersIn: "<>\"'.,;:)"))
        if isValid(full) {
            if (full.hasPrefix("/api/files/") || full.hasPrefix("api/files/")),
               let pIdx = full.range(of: " ("),
               !FileMentionLinker.isValidExtension(((full as NSString).lastPathComponent as NSString).pathExtension.lowercased()) {
                return String(full[..<pIdx.lowerBound]).trimmingCharacters(in: .whitespaces)
            }
            return full
        }
        if let ere = fileWithExtRe {
            let rns = rest as NSString
            if let em = ere.firstMatch(in: rest, range: NSRange(location: 0, length: rns.length)), em.range(at: 1).location != NSNotFound {
                let cand = rns.substring(with: em.range(at: 1)).trimmingCharacters(in: CharacterSet(charactersIn: "<>\"'.,;:)"))
                if isValid(cand) { return cand }
            }
        }
        return ""
    }
    static func parse(_ d: [String: Any], idx: Int) -> PromptTraceStep {
        let pick = { (m: [String: Any], ks: [String]) -> String in ks.compactMap { (m[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? "" }
        let args = (d["arguments"] as? [String: Any]) ?? (d["args"] as? [String: Any]) ?? [:], rawId = (d["id"] as? String) ?? ((d["id"] as? NSNumber)?.stringValue ?? "s-\(idx)"), rawText = pick(d, ["text"]), rawWho = pick(d, ["who"]).lowercased()
        let parsed = !rawText.isEmpty && ["tool", "tool-item", "command", "files", "edit", "read", "file", "search", "error", "subagent"].contains(rawWho) ? ChatEntry.fromStepRow(id: idx, who: rawWho, text: rawText)?.entry : nil
        let tool = pick(d, ["tool", "kind"]), cmd = pick(d, ["command"]), ep = pick(d, ["path", "file_path", "file", "target_file"]), argPath = ep.isEmpty ? pick(args, ["Path", "path", "file_path", "TargetFile", "AbsolutePath", "target_file"]) : ep
        let pf = (parsed?.stepKind == "edit" || parsed?.stepKind == "read") ? (parsed?.stepInput.split(separator: "\n", maxSplits: 1).first.map(String.init)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "") : ""
        let rawLbl = pick(d, ["label", "summary"])
        var label = !rawLbl.isEmpty ? rawLbl : (!cmd.isEmpty ? "exec \(cmd)" : (!tool.isEmpty && !argPath.isEmpty ? "\(tool) \(argPath)" : (parsed?.text.isEmpty == false ? parsed!.text : (!rawText.isEmpty ? rawText : (!tool.isEmpty ? tool : "Step")))))
        var filePath = !argPath.isEmpty ? argPath : pf
        if filePath.isEmpty {
            for probe in [label, rawText] where !probe.isEmpty {
                let cand = extractFilePath(fromActionLine: probe)
                if !cand.isEmpty { filePath = cand; break }
            }
        }
        if !filePath.isEmpty {
            let origPath = filePath
            filePath = PromptTimelineAttachment.normalizePath(filePath)
            if filePath.hasPrefix("/api/files/") {
                let leaf = String(filePath.dropFirst("/api/files/".count))
                for fake in [origPath, "attachments/\(leaf)", "files/\(leaf)"] where !fake.isEmpty && label.hasSuffix(fake) {
                    let prefix = String(label.dropLast(fake.count))
                    if !prefix.isEmpty && prefix.last?.isWhitespace == true {
                        label = prefix + leaf
                        break
                    }
                }
            }
        }
        let lowTool = tool.lowercased(), lowLbl = label.lowercased()
        let kind: String = parsed?.stepKind.isEmpty == false ? parsed!.stepKind
            : ((rawWho == "command" || !cmd.isEmpty || lowLbl.hasPrefix("exec ") || lowLbl.hasPrefix("$ ")) ? "cmd"
                : ((rawWho == "edit" || lowTool.contains("edit") || lowTool.contains("write") || lowTool.contains("patch") || lowLbl.hasPrefix("edit ") || lowLbl.hasPrefix("edited ") || lowLbl.hasPrefix("wrote ")) ? "edit"
                    : ((rawWho == "search" || lowTool.contains("search") || lowTool.contains("grep") || lowTool.contains("glob") || lowLbl.hasPrefix("search ") || lowLbl.hasPrefix("searched ") || lowLbl.hasPrefix("grep ")) ? "search"
                        : ((rawWho == "read" || rawWho == "file" || lowTool.contains("read") || lowTool.contains("view") || lowLbl.hasPrefix("read ") || lowLbl.hasPrefix("viewed ") || !filePath.isEmpty) ? "read" : "tool"))))
        let rawOut = pick(d, ["output", "detail"]), stepOut = !rawOut.isEmpty ? rawOut : (parsed?.stepOutput ?? ""), cleanOut = IdeStore.isRawJSONPayload(stepOut) ? "" : IdeStore.stripTrailingEndTurn(stepOut)
        let st = rawWho == "error" ? "error" : pick(d, ["status"]).lowercased(), durMs = (d["duration_ms"] as? NSNumber)?.intValue ?? 0
        let dur = ["working", "running", "inprogress", "in_progress"].contains(st) ? "running" : (durMs > 0 ? (durMs >= 1000 ? String(format: "%.1fs", Double(durMs) / 1000.0) : "\(durMs)ms") : "")
        let rawDiff = pick(d, ["diff", "patch"]), stepDiff = !rawDiff.isEmpty ? rawDiff : (!(parsed?.stepDiff.isEmpty ?? true) ? parsed!.stepDiff : (kind == "edit" ? ChatEntry.synthesizeUnifiedDiff(path: filePath, args: args) : ""))
        var add: Int = max((d["added"] as? NSNumber)?.intValue ?? 0, parsed?.stepAdded ?? 0)
        var rem: Int = max((d["removed"] as? NSNumber)?.intValue ?? 0, parsed?.stepRemoved ?? 0)
        if add == 0 && rem == 0 && !stepDiff.isEmpty { let dc = ChatEntry.diffCounts(fromDiff: stepDiff); add = dc.0; rem = dc.1 }
        let at: Int64 = (d["at"] as? NSNumber)?.int64Value ?? 0
        return PromptTraceStep(id: rawId, label: label, filePath: filePath, kind: kind, output: cleanOut, status: st, durationText: dur, diff: stepDiff, added: add, removed: rem, at: at)
    }
}

struct PromptTraceThought: Equatable { let at: Int64; let text: String; let durationMs: Int64; init(at: Int64, text: String, durationMs: Int64 = 0) { self.at = at; self.text = text; self.durationMs = durationMs } }
struct PromptTraceData: Equatable {
    let thinking: [String]; let thinkingItems: [PromptTraceThought]; let explicitThinkingDurationMs: Int64; let steps: [PromptTraceStep]; let subagents: [SubagentItem]
    init(thinking: [String], thinkingItems: [PromptTraceThought], explicitThinkingDurationMs: Int64 = 0, steps: [PromptTraceStep], subagents: [SubagentItem]) {
        self.thinking = thinking; self.thinkingItems = thinkingItems; self.explicitThinkingDurationMs = explicitThinkingDurationMs; self.steps = steps; self.subagents = subagents
    }
    var thinkingDurationMs: Int64 {
        let summed = thinkingItems.reduce(Int64(0)) { $0 + max(0, $1.durationMs) }; if summed > 0 { return summed }
        if explicitThinkingDurationMs > 0 { return explicitThinkingDurationMs }
        let ts = thinkingItems.map(\.at).filter { $0 > 0 }; guard let firstAt = ts.min() else { return 0 }
        var best = max(Int64(0), (ts.max() ?? firstAt) - firstAt)
        if let nextAt = steps.map(\.at).filter({ $0 > firstAt && $0 - firstAt < 3_600_000 }).min() { best = max(best, nextAt - firstAt) }
        return best
    }
    static func parse(_ raw: [String: Any]) -> PromptTraceData {
        let r = (raw["trace"] as? [String: Any]) ?? raw; var items: [PromptTraceThought] = []
        if let a = r["thinking"] as? [String] { items = a.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.map { PromptTraceThought(at: 0, text: $0) } }
        else if let a = r["thinking"] as? [[String: Any]] {
            items = a.compactMap { d in
                let t = (d["text"] as? String ?? d["content"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""; guard !t.isEmpty else { return nil }
                return PromptTraceThought(at: (d["at"] as? NSNumber)?.int64Value ?? 0, text: t, durationMs: max(Int64(0), (d["duration_ms"] as? NSNumber)?.int64Value ?? (d["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0))
            }
        }
        else if let one = (r["thinking"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !one.isEmpty { items = [PromptTraceThought(at: 0, text: one)] }
        let explicitDur: Int64 = max(Int64(0), (r["thinking_duration_ms"] as? NSNumber)?.int64Value ?? 0)
        let rawSteps: [[String: Any]] = r["steps"] as? [[String: Any]] ?? []
        let parsedSteps: [PromptTraceStep] = rawSteps.enumerated().map { PromptTraceStep.parse($1, idx: $0) }
        let rawSubs: [[String: Any]] = r["subagents"] as? [[String: Any]] ?? []
        let parsedSubs: [SubagentItem] = rawSubs.map(SubagentItem.init)
        let thoughts: [String] = items.map(\.text)
        return PromptTraceData(thinking: thoughts, thinkingItems: items, explicitThinkingDurationMs: explicitDur, steps: parsedSteps, subagents: parsedSubs)
    }
}

@MainActor final class PromptTimelineStore: ObservableObject {
    static let shared = PromptTimelineStore()
    @Published var byScope: [String: PromptTimelineData] = [:]; @Published var loadingScopes: Set<String> = []
    @Published var tracesByPrompt: [String: PromptTraceData] = [:]; @Published var loadingTraces: Set<String> = []
    @Published var optimisticByScope: [String: [PromptTimelineItem]] = [:]; @Published var optimisticScrollSeq: Int = 0
    static func scopeKey(projectSlug: String, taskId: Int?) -> String {
        let s = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines); return !s.isEmpty ? "proj:\(s.lowercased())" : (taskId.flatMap { $0 > 0 ? "task:\($0)" : nil } ?? "")
    }
    static func traceCacheKey(promptId: String, projectSlug: String, taskId: Int?) -> String {
        let s = scopeKey(projectSlug: projectSlug, taskId: taskId); return "\(s.isEmpty ? "global" : s)|\(promptId.trimmingCharacters(in: .whitespacesAndNewlines))"
    }
    private static func norm(_ raw: String) -> String { PromptTimelineItem.cleanContent(raw).text.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression).trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
    static func matchesAnyServerPrompt(_ opt: PromptTimelineItem, in prompts: [PromptTimelineItem]) -> Bool {
        let o = norm(opt.text)
        return prompts.contains { sp in
            guard !sp.isOptimistic && !sp.isHandoff && !opt.existingServerIds.contains(sp.id) && (sp.at == 0 || sp.at >= opt.at - 120_000) else { return false }
            if !opt.clientMsgId.isEmpty && sp.id == opt.clientMsgId { return true }
            let s = norm(sp.text)
            if !o.isEmpty && (s == o || (min(s.count, o.count) >= 16 && (s.contains(o) || o.contains(s)))) { return true }
            return o.isEmpty && !opt.attachments.isEmpty && !sp.attachments.isEmpty && sp.at >= opt.at - 10_000
        }
    }
    func appendOptimistic(clientMsgId: String, projectSlug: String, taskId: Int?, text: String, attachmentPaths: [String] = [], followUpTaskId: Int = 0, followUpTaskTitle: String = "") {
        let scope = { let s = Self.scopeKey(projectSlug: projectSlug, taskId: taskId); return s.isEmpty ? "pending" : s }(), existing = Set((byScope[scope]?.prompts ?? []).map(\.id))
        let at = max(Int64(Date().timeIntervalSince1970 * 1000), (byScope[scope]?.prompts.map(\.at).max() ?? 0) + 1)
        let atts = attachmentPaths.enumerated().compactMap { i, raw -> PromptTimelineAttachment? in let p = PromptTimelineAttachment.normalizePath(raw); guard !p.isEmpty else { return nil }; let nm = (p as NSString).lastPathComponent; return .init(id: "opt:\(i):\(p)", name: nm.isEmpty ? p : nm, path: p) }
        let item = PromptTimelineItem(id: "opt:\(clientMsgId)", at: at, text: text, who: "owner", senderName: "", senderProject: "", senderTaskId: 0, followupTaskId: followUpTaskId, followupTaskTitle: followUpTaskTitle, attachments: atts, tasks: [], replies: [], traceSummary: .empty, isOptimistic: true, clientMsgId: clientMsgId, existingServerIds: existing)
        var arr = optimisticByScope[scope] ?? []; arr.removeAll { $0.clientMsgId == clientMsgId }; arr.append(item); optimisticByScope[scope] = arr; optimisticScrollSeq &+= 1
    }
    func removeOptimistic(clientMsgId: String) {
        guard !clientMsgId.isEmpty else { return }
        for k in Array(optimisticByScope.keys) { guard var arr = optimisticByScope[k] else { continue }; arr.removeAll { $0.clientMsgId == clientMsgId }; if arr.isEmpty { optimisticByScope.removeValue(forKey: k) } else { optimisticByScope[k] = arr } }
    }
    func reassignOptimistic(clientMsgId: String, projectSlug: String, taskId: Int?) {
        let next = Self.scopeKey(projectSlug: projectSlug, taskId: taskId); guard !next.isEmpty else { return }
        for k in Array(optimisticByScope.keys) where k != next {
            guard var arr = optimisticByScope[k], let idx = arr.firstIndex(where: { $0.clientMsgId == clientMsgId }) else { continue }
            let moved = arr.remove(at: idx); if arr.isEmpty { optimisticByScope.removeValue(forKey: k) } else { optimisticByScope[k] = arr }
            var dst = optimisticByScope[next] ?? []; dst.removeAll { $0.clientMsgId == clientMsgId }; dst.append(moved); optimisticByScope[next] = dst; optimisticScrollSeq &+= 1; return
        }
    }
    func reconcileOptimistic(scope: String, serverPrompts: [PromptTimelineItem]) {
        guard var arr = optimisticByScope[scope], !arr.isEmpty else { return }
        let before = arr.count
        arr.removeAll { Self.matchesAnyServerPrompt($0, in: serverPrompts) }
        guard arr.count != before else { return }
        if arr.isEmpty { optimisticByScope.removeValue(forKey: scope) } else { optimisticByScope[scope] = arr }
    }
    func prompts(forScope scope: String, fallbackTasks: [TaskItem], allTasks: [TaskItem], subagents: [SubagentItem], projects: [ProjectItem], taskId: Int? = nil, isProjectScoped: Bool = false) -> [PromptTimelineItem] {
        let server = byScope[scope]?.prompts ?? []
        let base = !server.isEmpty ? server : PromptTimelineData.synthesize(tasks: fallbackTasks, allTasks: allTasks, subagents: subagents, projects: projects)
        let optIds: Set<Int> = isProjectScoped ? [] : Set(fallbackTasks.map(\.id) + (taskId.map { [$0] } ?? []))
        return (base + optimisticPrompts(forScope: scope, taskIds: optIds).filter { !Self.matchesAnyServerPrompt($0, in: base) })
            .sorted { ($0.at, $0.numericId, $0.id) < ($1.at, $1.numericId, $1.id) }
    }
    func optimisticPrompts(forScope scope: String, taskIds: Set<Int> = []) -> [PromptTimelineItem] {
        var out = optimisticByScope[scope] ?? [], seen = Set(out.map(\.id))
        for tid in taskIds where tid > 0 { for item in optimisticByScope["task:\(tid)"] ?? [] where seen.insert(item.id).inserted { out.append(item) } }
        return out
    }
}

extension IdeStore {
    nonisolated static func encodedPromptIdPathSegment(_ raw: String) -> String { var a = CharacterSet.alphanumerics; a.insert(charactersIn: "-._~"); return raw.addingPercentEncoding(withAllowedCharacters: a) ?? raw }
    func fetchPromptTimeline(projectSlug: String, taskId: Int?, beforeAt: Int64 = 0, silent: Bool = false) {
        let slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines), scope = PromptTimelineStore.scopeKey(projectSlug: slug, taskId: taskId); guard !scope.isEmpty else { return }
        let tl = PromptTimelineStore.shared; if !silent && tl.loadingScopes.contains(scope) { return }; if !silent { tl.loadingScopes.insert(scope) }
        let base = !slug.isEmpty ? "/api/projects/\(Self.encodedProjectSlugPathSegment(slug))/timeline" : "/api/tasks/\(taskId ?? 0)/timeline"
        Task {
            defer { if tl.loadingScopes.contains(scope) { tl.loadingScopes.remove(scope) } }
            guard let res = await api("GET", beforeAt > 0 ? "\(base)?before_at=\(beforeAt)" : base, timeout: 20, idempotent: true, silent: true) as? [String: Any] else { return }
            let p = PromptTimelineData.parse(res)
            if beforeAt > 0, let cur = tl.byScope[scope] {
                var seen = Set(p.prompts.map(\.id))
                let merged = PromptTimelineData(project: p.project, taskId: p.taskId, hasMore: p.hasMore, nextBeforeAt: p.nextBeforeAt, prompts: p.prompts + cur.prompts.filter { seen.insert($0.id).inserted })
                if tl.byScope[scope] != merged { tl.byScope[scope] = merged }
            } else if tl.byScope[scope] != p {
                tl.byScope[scope] = p
            }
            tl.reconcileOptimistic(scope: scope, serverPrompts: tl.byScope[scope]?.prompts ?? [])
        }
    }
    func fetchPromptTrace(promptId: String, projectSlug: String = "", taskId: Int? = nil, force: Bool = false) {
        let clean = promptId.trimmingCharacters(in: .whitespacesAndNewlines), slug = projectSlug.trimmingCharacters(in: .whitespacesAndNewlines), tl = PromptTimelineStore.shared
        let key = PromptTimelineStore.traceCacheKey(promptId: clean, projectSlug: slug, taskId: taskId)
        guard !clean.isEmpty, (force || tl.tracesByPrompt[key] == nil), !tl.loadingTraces.contains(key) else { return }
        tl.loadingTraces.insert(key); let enc = Self.encodedPromptIdPathSegment(clean), q = !slug.isEmpty ? "?project=\(Self.encodedPromptIdPathSegment(slug))" : ((taskId ?? 0) > 0 ? "?task_id=\(taskId!)" : "")
        Task { defer { tl.loadingTraces.remove(key) }; if let res = await api("GET", "/api/prompts/\(enc)/trace\(q)", timeout: 12, idempotent: true, silent: true) as? [String: Any] { tl.tracesByPrompt[key] = PromptTraceData.parse(res) } }
    }
}

// @synthesis: Flat borderless task-centric prompt timeline on Ink.bg with clickable image/diff/followup support and zero Lead prose replies.
struct PromptTimelineView: View {
    @ObservedObject var s: IdeStore; @ObservedObject private var tl = PromptTimelineStore.shared
    let projectSlug: String; let taskId: Int?; let projectLabel: String; let sortedSubs: [SubagentItem]
    let onOpenTask: (Int) -> Void; let onOpenProject: (String) -> Void; let onOpenAgentTask: (Int) -> Void
    @State private var expandedTraces: Set<String> = []; @State private var expandedThinking: Set<String> = []
    @State private var expandedGroups: Set<String> = []; @State private var expandedStepOutputs: Set<String> = []
    @State private var hoveredStepKey: String? = nil
    private var scopeKey: String { PromptTimelineStore.scopeKey(projectSlug: projectSlug, taskId: taskId) }
    private var localBaseDir: String? { projectSlug.isEmpty ? nil : s.resolvedProjectBaseDir(slug: projectSlug) }
    private func relTime(_ ms: Int64) -> String { guard ms > 0 else { return "" }; let a = IdeStore.ago(s.now, ms); return (a.isEmpty || a == "now" || a.hasSuffix("ago") || a.contains(" ")) ? a : "\(a) ago" }

    private func liveTaskMeta(_ pt: PromptTimelineTask, tasksById: [Int: TaskItem], backedMap: [Int: SubagentItem]) -> (glyph: TaskStatusGlyph, badge: String, isAlert: Bool, isReadDone: Bool, time: String) {
        let live = tasksById[pt.id], st = live?.status ?? pt.status
        let subW = live.map { CalmRailModel.isSubagentBackedWorking($0, backedMap: backedMap) } ?? !pt.activeSubagentId.isEmpty
        let done = live.map(CalmRailModel.isTaskDone) ?? (st == "done"), unread = live.map(CalmRailModel.isTaskUnreadDone) ?? (done && pt.unread), err = live.map { $0.status == "needs" && $0.effectiveNeedsIsError } ?? false
        let glyph: TaskStatusGlyph = (st == "working" || subW) ? .running : (st == "needs" ? (err ? .error : .waiting) : (done ? (unread ? .unreadDone : .readDone) : (st == "waiting_on" ? .dependency : .idle)))
        let badge = (st == "working" || subW) ? "Running" : (st == "needs" ? (err ? "Needs attention" : "Waiting") : (st == "waiting_on" ? "Waiting" : ((st == "open" || st == "queued") ? "Queued" : "")))
        return (glyph, badge, err, done && !unread, (live?.updated ?? pt.updated) > 0 ? IdeStore.ago(s.now, live?.updated ?? pt.updated) : "")
    }

    private func resolveFollowup(for p: PromptTimelineItem, parsedTitle: String, tasksById: [Int: TaskItem]) -> (id: Int, title: String) {
        var tid = p.followupTaskId, title = CalmRailModel.cleanTitle(!p.followupTaskTitle.isEmpty ? p.followupTaskTitle : parsedTitle)
        if tid <= 0 && !title.isEmpty {
            let nf = title.lowercased()
            if let hit = s.allTasks.reversed().first(where: { let ct = CalmRailModel.cleanTitle($0.title).lowercased(); return !ct.isEmpty && (ct == nf || (nf.count >= 14 && (ct.contains(nf) || nf.contains(ct)))) }) {
                tid = hit.id; let ct = CalmRailModel.cleanTitle(hit.title); if !ct.isEmpty { title = ct }
            }
        } else if tid > 0 && title.isEmpty, let live = tasksById[tid] { let ct = CalmRailModel.cleanTitle(live.title); title = ct.isEmpty ? "Task #\(tid)" : ct }
        return (tid, title)
    }

    private var fallbackTasks: [TaskItem] {
        if !projectSlug.isEmpty { return CalmRailModel.buildProjectLead(slug: projectSlug, allTasks: s.allTasks, projects: s.projects, liveSubagents: sortedSubs).leadAgent?.tasks ?? [] }
        guard let tid = taskId else { return [] }
        let gk = s.allTasks.first(where: { $0.id == tid && !$0.isOwnerTask })?.groupKey
        return s.allTasks.filter { $0.status != "dropped" && !$0.isSubagentTask && !$0.isOwnerTask && (gk != nil ? $0.groupKey == gk : $0.id == tid) }
    }

    private var scopedTaskSig: String {
        let all = s.allTasks
        if !projectSlug.isEmpty {
            let pl = CalmRailModel.projectLookup(for: s.projects)
            let canon = CalmRailModel.canonicalProjectSlug(projectSlug, lookup: pl)
            var cnt = 0; var maxUpd: Int64 = 0
            for t in all where t.status != "dropped" && CalmRailModel.canonicalProjectSlug(t.project, lookup: pl) == canon {
                cnt += 1; if t.updated > maxUpd { maxUpd = t.updated }
            }
            return "\(scopeKey)|\(cnt)|\(maxUpd)"
        }
        if let tid = taskId, tid > 0 {
            let gk = all.first(where: { $0.id == tid })?.groupKey
            var cnt = 0; var maxUpd: Int64 = 0
            for t in all where t.status != "dropped" && (gk != nil ? t.groupKey == gk : t.id == tid) {
                cnt += 1; if t.updated > maxUpd { maxUpd = t.updated }
            }
            return "\(scopeKey)|\(cnt)|\(maxUpd)"
        }
        return scopeKey
    }

    var body: some View {
        let data = tl.byScope[scopeKey], loading = tl.loadingScopes.contains(scopeKey)
        let backedMap = CalmRailModel.activeSubagentTaskMap(allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects)
        let tasksById = Dictionary(s.allTasks.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        let fbTasks = (data?.prompts.isEmpty ?? true) ? fallbackTasks : []
        let prompts = tl.prompts(forScope: scopeKey, fallbackTasks: fbTasks, allTasks: s.allTasks, subagents: sortedSubs, projects: s.projects, taskId: taskId, isProjectScoped: !projectSlug.isEmpty)
        let sig = scopedTaskSig
        VStack(alignment: .leading, spacing: 0) {
            if let data, data.hasMore, data.nextBeforeAt > 0 {
                Button { s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId, beforeAt: data.nextBeforeAt) } label: {
                    HStack(spacing: 6) { if loading { Spinner() }; Text("Load earlier prompts").font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted) }.frame(maxWidth: .infinity).frame(height: 32).contentShape(Rectangle())
                }.buttonStyle(HandPlain()).handCursor().padding(.bottom, 12)
            }
            if loading && prompts.isEmpty {
                HStack(spacing: 8) { Spinner(); Text("Loading prompts…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(.vertical, 16)
            } else if prompts.isEmpty {
                FlatHairlineList { Text("No prompts in \(projectLabel.isEmpty ? "this session" : projectLabel) yet.").font(Ink.bodyFont).foregroundStyle(Ink.faint).padding(.vertical, 16) }
            } else {
                ForEach(Array(prompts.enumerated()), id: \.element.id) { idx, p in
                    if idx > 0 { Hair().opacity(0.75) }
                    promptBlock(p, tasksById: tasksById, backedMap: backedMap)
                        .padding(.top, idx > 0 ? 18 : 4)
                        .padding(.bottom, 16)
                }
            }
            Color.clear.frame(height: 1).id("v5-prompt-timeline-bottom")
        }.onAppear { s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId) }.onChange(of: sig) { _, _ in s.fetchPromptTimeline(projectSlug: projectSlug, taskId: taskId, silent: data != nil) }
    }

    @ViewBuilder private func imageStrip(_ atts: [PromptTimelineAttachment]) -> some View {
        if !atts.isEmpty { ScrollView(.horizontal, showsIndicators: false) { HStack(spacing: 8) { ForEach(atts) { AttachmentPreview(path: $0.path, compact: true) } } } }
    }

    @ViewBuilder private func promptHeader(_ p: PromptTimelineItem) -> some View {
        if p.isHandoff {
            let lbl = !p.senderName.isEmpty ? p.senderName : (!p.senderProject.isEmpty ? p.senderProject : "Lead Agent")
            let canOpen = !p.senderProject.isEmpty || p.senderTaskId > 0
            let openSender: () -> Void = { if !p.senderProject.isEmpty { onOpenProject(p.senderProject) } else if p.senderTaskId > 0 { onOpenAgentTask(p.senderTaskId) } }
            HStack(spacing: 6) {
                Image(systemName: "envelope").font(.system(size: 11)).foregroundStyle(Ink.link)
                Text("Message from").font(Ink.metaFont).foregroundStyle(Ink.muted)
                Button(lbl, action: openSender).buttonStyle(HandPlain()).handCursor().font(Ink.metaFont(.medium)).foregroundStyle(canOpen ? Ink.link : Ink.muted).lineLimit(1).disabled(!canOpen)
                Spacer(minLength: 6)
                if p.at > 0 { Text(relTime(p.at)).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
            }
        } else {
            let ts = relTime(p.at)
            if p.isOptimistic || !ts.isEmpty {
                HStack(spacing: 6) {
                    Spacer()
                    if p.isOptimistic { HStack(spacing: 5) { Spinner(); Text("Sending…").font(Ink.metaFont).foregroundStyle(Ink.faint) } }
                    else if !ts.isEmpty { Text(ts).font(Ink.metaFont.monospacedDigit()).foregroundStyle(Ink.faint) }
                }
            }
        }
    }

    @ViewBuilder private func promptDerivedTasks(_ tasks: [PromptTimelineTask], tasksById: [Int: TaskItem], backedMap: [Int: SubagentItem]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(tasks) { pt in
                let m = liveTaskMeta(pt, tasksById: tasksById, backedMap: backedMap)
                let live = tasksById[pt.id]
                let isDone = live.map(CalmRailModel.isTaskDone) ?? (pt.status == "done")
                let isUnread = live.map(CalmRailModel.isTaskUnreadDone) ?? (isDone && pt.unread)
                let ttl = CalmRailModel.cleanTitle(pt.title)
                let isExc = m.glyph == .waiting || m.glyph == .error
                let rightLbl = !m.badge.isEmpty ? m.badge : m.time
                CalmRailTaskRowView(
                    glyph: m.glyph,
                    title: ttl.isEmpty ? "Untitled task" : ttl,
                    right: rightLbl,
                    exception: isExc,
                    alert: m.isAlert,
                    dimmed: m.isReadDone,
                    isDone: isDone,
                    isUnread: isUnread,
                    isChild: true,
                    onToggleRead: (live != nil && isDone) ? {
                        if isUnread { s.markPanelTaskReadImmediately(live!.id) }
                        else { s.recordOptimisticUnread(live!.id); s.setTaskReviewed(live!, reviewed: false) }
                    } : nil,
                    onOpen: { onOpenTask(pt.id) }
                )
            }
        }
    }

    @ViewBuilder private func promptBlock(_ p: PromptTimelineItem, tasksById: [Int: TaskItem], backedMap: [Int: SubagentItem]) -> some View {
        let isLive = !p.isOptimistic && p.tasks.contains { liveTaskMeta($0, tasksById: tasksById, backedMap: backedMap).glyph == .running }
        let traceOpen = expandedTraces.contains(p.id)
        let cleaned = PromptTimelineItem.cleanContent(p.text, existingAttachments: p.attachments)
        let fu = resolveFollowup(for: p, parsedTitle: cleaned.followupTitle, tasksById: tasksById)
        let imgAtts = cleaned.attachments.filter(\.isImage)
        let fileAtts = cleaned.attachments.filter { !$0.isImage }
        let ownerRaw = p.isHandoff ? "" : PromptTimelineItem.ownerInlineRaw(text: p.text, attachments: p.attachments, followupTaskId: fu.id, followupTitle: fu.title)

        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 6) {
                promptHeader(p)
                if p.isHandoff {
                    if fu.id > 0 {
                        Button { onOpenTask(fu.id) } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "arrow.turn.down.right").font(.system(size: 10.5, weight: .medium))
                                Text("Follow up on \(fu.title)").font(Ink.metaFont(.medium)).lineLimit(1)
                                Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
                            }.foregroundStyle(Ink.link).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                    }
                    if !cleaned.text.isEmpty {
                        Text(cleaned.text).font(Ink.bodyFont(.medium)).foregroundStyle(Ink.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    }
                    imageStrip(imgAtts)
                    if !fileAtts.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(fileAtts) { att in
                                    Button { _ = s.openFileTab(path: att.path, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir) } label: {
                                        HStack(spacing: 5) { FileTypeIcon(path: att.path, size: 12); Text(att.name).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1) }
                                            .padding(.horizontal, 7).frame(height: 24).background(Ink.card, in: RoundedRectangle(cornerRadius: 6))
                                    }.buttonStyle(HandPlain()).handCursor().help(att.path)
                                }
                            }
                        }
                    }
                } else if !ownerRaw.isEmpty {
                    OwnerInlineMessageView(raw: ownerRaw, taskId: fu.id, onOpenTask: onOpenTask)
                }
            }
            if !p.tasks.isEmpty { promptDerivedTasks(p.tasks, tasksById: tasksById, backedMap: backedMap) }
            if p.traceSummary.hasTrace || isLive {
                VStack(alignment: .leading, spacing: 6) {
                    Button {
                        if traceOpen { expandedTraces.remove(p.id) }
                        else { expandedTraces.insert(p.id); s.fetchPromptTrace(promptId: p.id, projectSlug: projectSlug, taskId: taskId, force: isLive) }
                    } label: {
                        HStack(spacing: 5) {
                            Text(p.traceSummary.label(isLive: isLive)).font(Ink.metaFont(.medium)).foregroundStyle(Ink.faint)
                            Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(traceOpen ? 180 : 0))
                            Spacer()
                        }.frame(minHeight: 24).contentShape(Rectangle())
                    }.buttonStyle(HandPlain()).handCursor()
                    if traceOpen { traceBody(p, isLive: isLive) }
                }
            }
        }
    }

    @ViewBuilder private func traceStepRow(_ st: PromptTraceStep, promptId: String, indented: Bool = false) -> some View {
        let openable = !st.filePath.isEmpty, interactive = openable || st.hasOutput
        let outKey = "\(promptId):\(st.id)", outOpen = expandedStepOutputs.contains(outKey), isHover = hoveredStepKey == outKey && interactive
        VStack(alignment: .leading, spacing: 4) {
            Button {
                if openable { _ = s.openFileTab(path: st.filePath, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir, inlineDiff: st.diff.isEmpty ? nil : st.diff, preferDiff: st.kind == "edit") }
                else if st.hasOutput { if outOpen { expandedStepOutputs.remove(outKey) } else { expandedStepOutputs.insert(outKey) } }
            } label: {
                HStack(spacing: 8) {
                    if st.isRunning { Spinner(accent: true) }
                    else if st.isFailed { Image(systemName: "xmark").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Ink.alert).frame(width: 12) }
                    FileStepLabel(label: st.label, filePath: openable ? st.filePath : "", font: mono(11.5), iconSize: 13, fallbackColor: openable ? Ink.text : Ink.muted)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if st.added > 0 { Text("+\(st.added)").font(mono(11)).foregroundStyle(Ink.good).fixedSize() }
                    if st.removed > 0 { Text("-\(st.removed)").font(mono(11)).foregroundStyle(Ink.alert).fixedSize() }
                    if !st.durationText.isEmpty { Text(st.durationText).font(Ink.metaFont.monospacedDigit()).foregroundStyle(st.isRunning ? Ink.honey : Ink.faint).fixedSize() }
                }.padding(.leading, indented ? 18 : 6).padding(.trailing, 6).frame(minHeight: 28)
                    .background(isHover ? Ink.hover : Color.clear, in: RoundedRectangle(cornerRadius: 6)).contentShape(Rectangle())
            }.buttonStyle(HandPlain()).disabled(!interactive).onHover { over in hoveredStepKey = over ? outKey : (hoveredStepKey == outKey ? nil : hoveredStepKey) }
            if outOpen && st.hasOutput {
                Text(TraceCraftHelpers.renderAnsiTerminalOutput(st.output, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir)).font(mono(11.5)).foregroundStyle(Ink.muted).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    .environment(\.openURL, OpenURLAction { url in s.openHiveTarget(url.absoluteString, projectSlug: projectSlug.isEmpty ? nil : projectSlug, baseDir: localBaseDir); return .handled }).padding(.leading, indented ? 24 : 12).padding(.trailing, 8).padding(.bottom, 6)
            }
        }
    }

    @ViewBuilder private func traceBody(_ p: PromptTimelineItem, isLive: Bool) -> some View {
        let traceKey = PromptTimelineStore.traceCacheKey(promptId: p.id, projectSlug: projectSlug, taskId: taskId)
        let trace = tl.tracesByPrompt[traceKey]
        let loading = tl.loadingTraces.contains(traceKey)
        VStack(alignment: .leading, spacing: 12) {
            if loading && trace == nil {
                HStack(spacing: 8) { Spinner(); Text("Loading trace…").font(Ink.metaFont).foregroundStyle(Ink.faint) }.padding(.vertical, 4)
            } else if let trace {
                if !trace.thinking.isEmpty {
                    let open = expandedThinking.contains(p.id)
                    let dur = trace.thinkingDurationMs > 0 ? trace.thinkingDurationMs : p.traceSummary.thinkingDurationMs
                    let thinkLabel = TraceCraftHelpers.formatThoughtSummary(durationMs: dur, live: isLive, defaultLabel: "Thinking")
                    VStack(alignment: .leading, spacing: 6) {
                        Button { if open { expandedThinking.remove(p.id) } else { expandedThinking.insert(p.id) } } label: {
                            HStack(spacing: 5) { Text(thinkLabel).font(Ink.metaFont(.medium).monospacedDigit()); Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).rotationEffect(.degrees(open ? 180 : 0)); Spacer(minLength: 0) }.foregroundStyle(Ink.faint).contentShape(Rectangle())
                        }.buttonStyle(HandPlain()).handCursor()
                        if open {
                            Text(trace.thinking.joined(separator: "\n\n")).font(Ink.metaFont).foregroundStyle(Ink.muted).lineSpacing(2).textSelection(.enabled).fixedSize(horizontal: false, vertical: true).padding(.leading, 12)
                        }
                    }
                }
                if !trace.steps.isEmpty {
                    let groups = TraceCraftHelpers.groupPromptSteps(trace.steps)
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(groups) { grp in
                            if grp.isSingle, let only = grp.steps.first {
                                traceStepRow(only, promptId: p.id)
                            } else {
                                let gKey = "\(p.id):\(grp.id)", gOpen = expandedGroups.contains(gKey)
                                VStack(alignment: .leading, spacing: 4) {
                                    Button { if gOpen { expandedGroups.remove(gKey) } else { expandedGroups.insert(gKey) } } label: {
                                        HStack(spacing: 5) {
                                            Text(grp.summary).font(Ink.metaFont(.medium)).foregroundStyle(Ink.muted).lineLimit(1)
                                            Image(systemName: "chevron.down").font(.system(size: 8.5, weight: .semibold)).foregroundStyle(Ink.faint).rotationEffect(.degrees(gOpen ? 180 : 0))
                                            Spacer()
                                        }.padding(.horizontal, 6).frame(minHeight: 28).contentShape(Rectangle())
                                    }.buttonStyle(HandPlain()).handCursor()
                                    if gOpen {
                                        VStack(alignment: .leading, spacing: 4) {
                                            ForEach(grp.steps) { st in traceStepRow(st, promptId: p.id, indented: true) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !trace.subagents.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(trace.subagents) { sub in
                            let subTitle = sub.name.isEmpty ? "Subagent" : sub.name
                            let subGlyph: TaskStatusGlyph = sub.isError ? .error : (sub.isOwnerWaiting ? .waiting : (sub.isWorking ? .running : .readDone))
                            let subRight = sub.isError ? "Failed" : (sub.isOwnerWaiting ? "Waiting" : (sub.isWorking ? "Running" : ""))
                            CalmRailTaskRowView(
                                glyph: subGlyph, title: subTitle, right: subRight,
                                exception: sub.isOwnerWaiting || sub.isError, alert: sub.isError,
                                dimmed: false, isDone: false, isUnread: false, isChild: true,
                                onOpen: { _ = s.openSubagentTab(subId: sub.id, title: subTitle, taskId: taskId ?? sub.taskId, projectSlug: projectSlug) }
                            )
                        }
                    }
                }
            } else {
                Text("No trace details recorded.").font(Ink.metaFont).foregroundStyle(Ink.faint).padding(.vertical, 4)
            }
        }.padding(.leading, 8).padding(.top, 2)
    }
}
