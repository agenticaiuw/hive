import Foundation

// MARK: - Safe JSON Serialization & Native Shell Models

private func sanitizeJSONValue(_ v: Any) -> Any {
    if v is NSNull || v is String { return v }
    if let n = v as? NSNumber { return (CFGetTypeID(n) == CFBooleanGetTypeID() || n.doubleValue.isFinite) ? n : 0 }
    if let d = v as? Double { return d.isFinite ? d : 0 }; if let f = v as? Float { return f.isFinite ? f : 0 }
    if let a = v as? [Any] { return a.map(sanitizeJSONValue) }; if let d = v as? [String: Any] { return d.mapValues(sanitizeJSONValue) }
    return "\(v)"
}

/// Validates and sanitizes values before JSON encoding so primitives, NSNull, and NaN never throw ObjC `NSInvalidArgumentException`.
func safeJSONData(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> Data? {
    if JSONSerialization.isValidJSONObject(obj) { return try? JSONSerialization.data(withJSONObject: obj, options: options) } // @rule-exempt:hive.no-raw-swift-json-serialization reason="validated by isValidJSONObject inside safeJSONData"
    let c = sanitizeJSONValue(obj)
    let ok = options.contains(.fragmentsAllowed) ? (c is String || c is NSNumber || c is NSNull || JSONSerialization.isValidJSONObject(c)) : JSONSerialization.isValidJSONObject(c)
    return ok ? (try? JSONSerialization.data(withJSONObject: c, options: options)) : nil // @rule-exempt:hive.no-raw-swift-json-serialization reason="sanitized and validated inside safeJSONData"
}

func safeJSONString(_ obj: Any, options: JSONSerialization.WritingOptions = []) -> String? {
    safeJSONData(obj, options: options).flatMap { String(data: $0, encoding: .utf8) }
}

struct ProjectItem: Identifiable, Equatable {
    var id: String { slug }
    let slug, title, path: String
    var status: String = "active"
    var leadAgentId: Int = 0
    var leadTaskId: Int = 0
    var hasFolder: Bool
    var vmPath: String
    var defaultNodes: [String]
    var doneCount: Int = 0
    var unreadDoneCount: Int = 0
    var subagentOwnerWaitingCount: Int = 0
    var serverWaitingCount: Int? = nil
    var lastOutcomeAt: Int64 = 0
    var createdAt: Int64 = 0
    init(slug: String, title: String, path: String, status: String = "active", leadAgentId: Int = 0, leadTaskId: Int = 0, hasFolder: Bool? = nil, vmPath: String = "", defaultNodes: [String] = [], doneCount: Int = 0, unreadDoneCount: Int = 0, subagentOwnerWaitingCount: Int = 0, serverWaitingCount: Int? = nil, lastOutcomeAt: Int64 = 0, createdAt: Int64 = 0) {
        self.slug = slug; self.title = title; self.path = path
        self.status = status; self.leadAgentId = leadAgentId; self.leadTaskId = leadTaskId
        self.vmPath = vmPath; self.defaultNodes = defaultNodes
        self.hasFolder = hasFolder ?? (!path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !vmPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        self.doneCount = doneCount; self.unreadDoneCount = unreadDoneCount
        self.subagentOwnerWaitingCount = subagentOwnerWaitingCount
        self.serverWaitingCount = serverWaitingCount
        self.lastOutcomeAt = lastOutcomeAt; self.createdAt = createdAt
    }
}

struct TaskItem: Identifiable, Equatable {
    let id: Int; var title: String; var status: String; var project: String; var need: String; var updated: Int64
    var sessionTitle = "", why = "", outcome = "", progress = "", mode = "", device = ""
    var hasView = false, question = "", viewRev: Int64 = 0, parentTaskId = 0, handoffFrom = ""
    var agentId = 0, agentRole = "", agentKind = "", agentName = "", provider = ""
    var needsIsError: Bool? = nil
    var hasPendingApproval = false
    var isSystemService = false
    var assignee = "agent"
    var sessionIsExternal = false
    var executionTarget = ""
    var needsKind = ""
    var subagentOwnerWaitingCount = 0
    var waitingSubagentIds: [String] = []
    var outcomeAt: Int64 = 0
    var at: Int64 = 0
    var displayTitle: String { sessionTitle.isEmpty ? title : sessionTitle }
    var isOwnerTask: Bool { assignee == "owner" }
    var isSubagentTask: Bool {
        parentTaskId > 0 || !handoffFrom.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || agentRole == "subagent" || mode == "subagent"
    }
    var effectiveNeedsIsError: Bool {
        guard status != "waiting_on" else { return false }
        return needsIsError ?? (status == "queued" && !why.isEmpty)
    }
    var isPausedNonOwner: Bool {
        let k = needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return status == "needs" && (k == "parent" || k == "harness")
    }
    var isOwnerWaitingTask: Bool {
        guard status == "needs" else { return false }
        let k = needsKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return k == "owner" || (k.isEmpty && !effectiveNeedsIsError)
    }
    var countsAsWaiting: Bool {
        !isOwnerTask && ((status == "needs" && !isPausedNonOwner) || subagentOwnerWaitingCount > 0)
    }
    var isExternalSession: Bool {
        if ["worker", "subagent", "orchestrator"].contains(agentRole) { return false }
        if agentId > 0 && !sessionIsExternal { return false }
        return agentRole == "external" || mode == "external" || sessionIsExternal
    }
    var decisionPrompt: String { [question, need, why, title].first { !$0.isEmpty } ?? "" }
}

struct OutboundPreview: Equatable {
    let recipients, cc, bcc, subject, body, html, rawDetail, kind: String
    init(recipients: String = "", cc: String = "", bcc: String = "", subject: String = "", body: String = "", html: String = "", rawDetail: String = "", kind: String = "") {
        self.recipients = recipients; self.cc = cc; self.bcc = bcc; self.subject = subject
        self.body = body; self.html = html; self.rawDetail = rawDetail; self.kind = kind
    }
    var hasHtml: Bool { !html.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    var hasHeaders: Bool { !recipients.isEmpty || !cc.isEmpty || !bcc.isEmpty || !subject.isEmpty }
    var isEmpty: Bool { recipients.isEmpty && cc.isEmpty && bcc.isEmpty && subject.isEmpty && body.isEmpty && html.isEmpty }
}

struct ApprovalItem: Identifiable, Equatable {
    static let askFirstActions: Set<String> = ["payment_card", "destructive_shell", "git_push", "install_addon", "publish_addon", "outbound_message", "publish_action", "restart_hive", "one_way_door"]
    let id: String; let taskId: Int; let agentId: Int; let tool, action, summary, targetApp, targetUrl, status: String
    let taskTitle: String, detail: String?, previewHtml: String; let canAlwaysAllow: Bool
    let directExec: Bool; let directExecSilent: Bool
    let project, folder, agentName, purpose: String
    init(id: String, taskId: Int, agentId: Int = 0, tool: String, action: String, summary: String, targetApp: String, targetUrl: String, status: String, taskTitle: String, detail: String?, previewHtml: String = "", canAlwaysAllow: Bool? = nil, directExec: Bool = false, directExecSilent: Bool = false, project: String = "", folder: String = "", agentName: String = "", purpose: String = "") {
        self.id = id; self.taskId = taskId; self.agentId = agentId; self.tool = tool; self.action = action; self.summary = summary
        self.targetApp = targetApp; self.targetUrl = targetUrl; self.status = status; self.taskTitle = taskTitle; self.detail = detail
        self.previewHtml = previewHtml
        self.canAlwaysAllow = canAlwaysAllow ?? !Self.askFirstActions.contains(action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
        self.directExec = directExec; self.directExecSilent = directExecSilent
        self.project = project; self.folder = folder; self.agentName = agentName; self.purpose = purpose
    }
    var rescue: Bool { tool == "human_rescue" }
    func primaryActionLabel(hasEdits: Bool) -> String {
        if rescue { return "I finished this" }
        let a = action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if isOutbound { return hasEdits ? "Send edited" : (directExec ? "Send now" : "Approve & send") }
        if directExec && !hasEdits {
            switch a {
            case "restart_hive": return "Restart & Install Now"
            case "rename_session": return "Rename now"
            case "install_addon": return "Install now"
            case "publish_addon": return "Publish now"
            case "git_push": return "Push now"
            default: return "Run now"
            }
        }
        return hasEdits ? "Approve edited" : "Approve"
    }
    var isOutbound: Bool {
        let a = action.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return a == "outbound_message" || a == "publish_action" || tool == "publish_approval" || !previewHtml.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private static func hexVal(_ b: UInt8) -> UInt8? {
        switch b { case 48...57: return b - 48; case 65...70: return b - 55; case 97...102: return b - 87; default: return nil }
    }
    static func decodeQuery(_ s: String, plusAsSpace: Bool, keepEmailPlus: Bool = false) -> String {
        let bytes = Array(s.utf8); var out: [UInt8] = []; out.reserveCapacity(bytes.count); var i = 0
        while i < bytes.count {
            if bytes[i] == 37 && i + 2 < bytes.count, let h = hexVal(bytes[i + 1]), let l = hexVal(bytes[i + 2]) {
                out.append((h << 4) | l); i += 3; continue
            }
            if plusAsSpace && bytes[i] == 43 {
                var keep = false
                if keepEmailPlus && i > 0 {
                    let prev = bytes[i - 1], isLocal = (prev >= 48 && prev <= 57) || (prev >= 65 && prev <= 90) || (prev >= 97 && prev <= 122) || prev == 46 || prev == 95 || prev == 45
                    let tail = String(decoding: bytes[(i + 1)...], as: UTF8.self)
                    let seg = tail.split(whereSeparator: { ",; <>+".contains($0) }).first.map(String.init) ?? tail
                    keep = isLocal && (seg.contains("@") || seg.contains("%40")) && !seg.contains("%2C") && !seg.contains("%2c") && !seg.contains("%20") && !seg.contains("%3C")
                }
                out.append(keep ? 43 : 32)
            } else { out.append(bytes[i]) }
            i += 1
        }
        return String(decoding: out, as: UTF8.self).replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
    }
    static func friendlyHost(_ rawUrl: String) -> String {
        let h = (URL(string: rawUrl)?.host ?? "").lowercased().replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression)
        switch h {
        case "mail.google.com", "inbox.google.com": return "Gmail"
        case "outlook.live.com", "outlook.office.com", "outlook.office365.com", "outlook.cloud.microsoft": return "Outlook"
        case "mail.yahoo.com": return "Yahoo Mail"
        case "mail.proton.me", "mail.protonmail.com": return "Proton Mail"
        case "app.fastmail.com", "fastmail.com": return "Fastmail"
        case "x.com", "twitter.com": return "X"
        case "linkedin.com": return "LinkedIn"
        case "threads.net", "threads.com": return "Threads"
        default: return h
        }
    }
    static func isLikelyRawJS(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines); guard !t.isEmpty, !t.hasPrefix("{") else { return false }
        let l = t.lowercased()
        let prefixes = ["(() =>", "(()=>{", "(()=>", "(function", "async (", "async(", "async function", "function ", "function(", "const ", "let ", "var ", "fetch(", "document.", "window.", "await "]
        if prefixes.contains(where: { l.hasPrefix($0) }) { return true }
        let markers = ["document.queryselector", "document.getelementbyid", ".dispatchevent(", "xmlhttprequest", "new formdata(", "=> {", "=>{"]
        if markers.contains(where: { l.contains($0) }) { return true }
        return (l.contains(".click()") && (l.contains("document.") || l.contains("queryselector") || l.contains("const ") || l.contains("let ")))
            || ((l.contains("fetch(") || l.contains("fetch (")) && (l.contains("method:") || l.contains("'post'") || l.contains("\"post\"") || l.contains("body:")))
    }
    static func decodeComposeURL(_ raw: String) -> OutboundPreview? {
        var cand = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if cand.lowercased().hasPrefix("page:") { cand = String(cand.dropFirst(5)).trimmingCharacters(in: .whitespacesAndNewlines) }
        guard let url = cand.split(whereSeparator: \.isWhitespace).first.map(String.init), !url.isEmpty else { return nil }
        let low = url.lowercased()
        let parsePairs: (String) -> [(String, String)] = { qs in
            qs.split(separator: "&").compactMap { part in
                let kv = part.split(separator: "=", maxSplits: 1); guard kv.count == 2 else { return nil }
                return (decodeQuery(String(kv[0]), plusAsSpace: true).trimmingCharacters(in: .whitespaces).lowercased(), String(kv[1]))
            }
        }
        if low.hasPrefix("mailto:") {
            let rest = String(url.dropFirst(7)), parts = rest.split(separator: "?", maxSplits: 1)
            var to = decodeQuery(String(parts[0]), plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines), cc = "", bcc = "", subj = "", body = ""
            if parts.count == 2 {
                for (k, v) in parsePairs(String(parts[1])) {
                    switch k {
                    case "to" where to.isEmpty: to = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "cc": cc = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "bcc": bcc = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "subject", "su": subj = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    case "body": body = decodeQuery(v, plusAsSpace: false).trimmingCharacters(in: .whitespacesAndNewlines)
                    default: break
                    }
                }
            }
            let p = OutboundPreview(recipients: to, cc: cc, bcc: bcc, subject: subj, body: body, rawDetail: url, kind: "email")
            return p.isEmpty ? nil : p
        }
        guard low.hasPrefix("http://") || low.hasPrefix("https://") else { return nil }
        let host = (URL(string: url)?.host ?? "").lowercased().replacingOccurrences(of: #"^www\."#, with: "", options: .regularExpression)
        let hashParts = url.split(separator: "#", maxSplits: 1), preHash = String(hashParts[0]), hashStr = hashParts.count > 1 ? String(hashParts[1]) : ""
        let qParts = preHash.split(separator: "?", maxSplits: 1), basePath = String(qParts[0]).lowercased()
        var pairs = qParts.count > 1 ? parsePairs(String(qParts[1])) : []
        if let hq = hashStr.split(separator: "?", maxSplits: 1).dropFirst().first { pairs.append(contentsOf: parsePairs(String(hq))) }
        guard !pairs.isEmpty else { return nil }
        let isMail = ["mail.google.com", "inbox.google.com", "mail.yahoo.com", "mail.proton.me", "mail.protonmail.com", "app.fastmail.com", "fastmail.com"].contains(host)
            || host.hasPrefix("outlook.") || host.hasPrefix("mail.") || host.hasPrefix("webmail.") || basePath.contains("/compose")
            || pairs.contains { ($0.0 == "view" && $0.1.lowercased() == "cm") || ($0.0 == "fs" && $0.1 == "1") }
            || (pairs.contains { $0.0 == "to" && ($0.1.contains("@") || $0.1.contains("%40")) } && pairs.contains { ["su", "subject", "body"].contains($0.0) })
        if isMail {
            var to = "", cc = "", bcc = "", subj = "", body = ""
            for (k, v) in pairs {
                switch k {
                case "to", "recipients": if to.isEmpty { to = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "cc": if cc.isEmpty { cc = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "bcc": if bcc.isEmpty { bcc = decodeQuery(v, plusAsSpace: true, keepEmailPlus: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "su", "subject": if subj.isEmpty { subj = decodeQuery(v, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                case "body": if body.isEmpty { body = decodeQuery(v, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }
                default: break
                }
            }
            let p = OutboundPreview(recipients: to, cc: cc, bcc: bcc, subject: subj, body: body, rawDetail: url, kind: "email")
            return p.isEmpty ? nil : p
        }
        if ["x.com", "twitter.com", "threads.net", "threads.com"].contains(host) && basePath.contains("/intent/"),
           let txt = pairs.first(where: { $0.0 == "text" }).map({ decodeQuery($0.1, plusAsSpace: true).trimmingCharacters(in: .whitespacesAndNewlines) }), !txt.isEmpty {
            return OutboundPreview(body: txt, rawDetail: url, kind: "post")
        }
        return nil
    }
    var outboundPreview: OutboundPreview? {
        let raw = (detail ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let explicitHtml = previewHtml.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty || !explicitHtml.isEmpty || (isOutbound && !targetUrl.isEmpty) else { return nil }
        if raw.hasPrefix("{"), let d = raw.data(using: .utf8),
           let obj = try? JSONSerialization.jsonObject(with: d) as? [String: Any],
           (obj["format"] as? String) == "outbound_preview" {
            let g = { (k: String) in (obj[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
            let html = explicitHtml.isEmpty ? g("html") : explicitHtml
            let p = OutboundPreview(recipients: g("recipients").isEmpty ? g("to") : g("recipients"), cc: g("cc"), bcc: g("bcc"), subject: g("subject"), body: g("body").isEmpty ? g("text") : g("body"), html: html, rawDetail: g("raw_detail"), kind: g("kind"))
            return p.isEmpty ? nil : p
        }
        guard isOutbound else { return nil }
        if explicitHtml.isEmpty, let decoded = Self.decodeComposeURL(raw) ?? (raw.isEmpty ? Self.decodeComposeURL(targetUrl) : nil) { return decoded }
        if explicitHtml.isEmpty && Self.isLikelyRawJS(raw) {
            let site = Self.friendlyHost(targetUrl)
            let msg = site.isEmpty ? "Sends or publishes live content immediately." : "Sends or publishes live content on \(site)."
            return OutboundPreview(body: msg, rawDetail: raw, kind: "outbound")
        }
        var recipients = "", cc = "", bcc = "", subject = "", bodyLines: [String] = [], rawUrl = "", inBody = false
        for line in raw.components(separatedBy: .newlines) {
            let t = line.trimmingCharacters(in: .whitespaces), low = t.lowercased()
            if low.hasPrefix("page: http://") || low.hasPrefix("page: https://") {
                if let decoded = Self.decodeComposeURL(t) {
                    if recipients.isEmpty { recipients = decoded.recipients }; if cc.isEmpty { cc = decoded.cc }
                    if bcc.isEmpty { bcc = decoded.bcc }; if subject.isEmpty { subject = decoded.subject }
                    if bodyLines.isEmpty && !decoded.body.isEmpty { bodyLines.append(decoded.body); inBody = true }
                    rawUrl = decoded.rawDetail
                } else { rawUrl = String(t.dropFirst(5)).trimmingCharacters(in: .whitespaces) }
                continue
            }
            if !inBody && (low.hasPrefix("to:") || low.hasPrefix("recipients:") || low.hasPrefix("audience:")) { recipients = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces) }
            else if !inBody && low.hasPrefix("cc:") { cc = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces) }
            else if !inBody && low.hasPrefix("bcc:") { bcc = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces) }
            else if !inBody && low.hasPrefix("subject:") { subject = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces) }
            else if !inBody && low.hasPrefix("body:") { inBody = true; let rest = t.split(separator: ":", maxSplits: 1).dropFirst().joined().trimmingCharacters(in: .whitespaces); if !rest.isEmpty { bodyLines.append(rest) } }
            else { bodyLines.append(line) }
        }
        let body = bodyLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        let looksHtml = explicitHtml.isEmpty && body.range(of: #"<(?:html|body|div|table|p|h[1-6]|section|article)\b"#, options: [.regularExpression, .caseInsensitive]) != nil
        let html = !explicitHtml.isEmpty ? explicitHtml : (looksHtml ? body : "")
        let p = OutboundPreview(recipients: recipients, cc: cc, bcc: bcc, subject: subject, body: looksHtml ? "" : body, html: html, rawDetail: rawUrl)
        return p.isEmpty ? nil : p
    }
    var cleanSummary: String {
        var text = summary.trimmingCharacters(in: .whitespacesAndNewlines)
        for prefix in ["Run on Mac: ", "Run on Windows: ", "Run on VM: "] {
            if text.hasPrefix(prefix) { text = String(text.dropFirst(prefix.count)); break }
        }
        let low = text.lowercased()
        let robotic = low.hasPrefix("send or post on ") || low.hasPrefix("publish or send ") || low.hasPrefix("run javascript") || low.contains(" via page script") || (low.contains(": click \"") && (low.contains("mail.google.com") || low.contains("outlook.") || outboundPreview?.recipients.contains("@") == true))
        if robotic {
            if let p = outboundPreview, !p.recipients.isEmpty {
                let first = p.recipients.split(whereSeparator: { $0 == "," || $0 == ";" }).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                let rec = first.count > 1 ? "\(first[0]) + \(first.count - 1) more" : (first.first ?? p.recipients)
                let su = p.subject.trimmingCharacters(in: .whitespacesAndNewlines)
                return (!su.isEmpty && !su.contains("\n") && su.count <= 56) ? "Send email to \(rec) — \(su)" : "Send email to \(rec)"
            }
            let site = Self.friendlyHost(targetUrl)
            if ["Gmail", "Outlook", "Yahoo Mail", "Proton Mail", "Fastmail"].contains(site) { return "Send email via \(site)" }
            if !site.isEmpty { return low.contains("publish") ? "Publish on \(site)" : "Send on \(site)" }
        }
        return text.isEmpty ? "Approve action" : text
    }
    var contextProjectLabel: String {
        let p = project.trimmingCharacters(in: .whitespacesAndNewlines); if !p.isEmpty { return p }
        let f = folder.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        let base = f.split(separator: "/").last.map(String.init) ?? ""
        return !base.isEmpty ? base : targetApp.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    var contextSubjectLabel: String {
        let raw = taskTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidate = raw.isEmpty ? agentName.trimmingCharacters(in: .whitespacesAndNewlines) : raw
        guard !candidate.isEmpty else { return "" }
        if candidate.caseInsensitiveCompare(contextProjectLabel) == .orderedSame || candidate.caseInsensitiveCompare(cleanSummary) == .orderedSame { return "" }
        return candidate
    }
    var cleanPurpose: String {
        let p = purpose.trimmingCharacters(in: .whitespacesAndNewlines); guard !p.isEmpty else { return "" }
        if p.caseInsensitiveCompare(cleanSummary) == .orderedSame { return "" }
        let tt = taskTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        if !tt.isEmpty && p.caseInsensitiveCompare(tt) == .orderedSame { return "" }
        return p
    }
    var cleanDetail: String? {
        if outboundPreview != nil { return nil }
        let raw = [detail ?? "", targetUrl, targetApp].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty }
        guard let raw, raw.caseInsensitiveCompare(cleanSummary) != .orderedSame else { return nil }
        return raw
    }
}

struct NodeItem: Identifiable, Equatable {
    let id, name, kind: String; let seen: Int64; var engine = ""; var online: Bool? = nil
    func isOnline(now: Int64) -> Bool { online ?? (now - seen < 90_000) }
}

struct VoiceSettings {
    enum Route { case local, vm }
    let runOn: String
    let autoPaste, copyClipboard: Bool
    let vmInstalled: Bool?
    init(_ status: [String: Any] = [:]) {
        let settings = status["settings"] as? [String: Any] ?? status
        runOn = settings["run_on"] as? String ?? "auto"
        autoPaste = settings["auto_paste"] as? Bool ?? true
        copyClipboard = settings["copy_clipboard"] as? Bool ?? true
        vmInstalled = status["vm_installed"] as? Bool
    }
    func route(local: Bool, server: Bool) -> Route? {
        if runOn != "vm", local { return .local }
        if runOn != "local", server, vmInstalled != false { return .vm }
        return nil
    }
}

struct QuickTask: Identifiable { let id: Int; let title, status: String }

struct TtsStatusInfo: Equatable {
    var vmInstalled = false
    var localInstalled = false
    var runOn = "auto"
    var sizeMb = 310
    var model = "kokoro-en-v0_19"
    var anyReady: Bool { localInstalled || vmInstalled }
}

struct PendingTtsDownload: Equatable {
    let text: String
    let label: String
    let sizeMb: Int
}

struct PendingAttachment: Equatable, Sendable {
    static let defaultMaxUploadBytes: Int64 = 25 * 1024 * 1024
    let name, localPath: String; let fileSize: Int64; let isLocalPathRef: Bool
    var url: URL { URL(fileURLWithPath: localPath) }
    var inlineReferenceText: String { "[File: \(name) (local Mac path: \(localPath), \(Self.formattedByteSize(fileSize)))]" }
    static func from(url: URL, maxUploadBytes: Int64 = defaultMaxUploadBytes) -> PendingAttachment? {
        let scoped = url.startAccessingSecurityScopedResource(); defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let res = url.standardizedFileURL, path = res.path; var isDir: ObjCBool = false
        guard !path.isEmpty, FileManager.default.fileExists(atPath: path, isDirectory: &isDir), !isDir.boolValue, FileManager.default.isReadableFile(atPath: path) else { return nil }
        let target = res.resolvingSymlinksInPath()
        guard let sz = (try? target.resourceValues(forKeys: [.fileSizeKey]).fileSize).map(Int64.init) ?? ((try? FileManager.default.attributesOfItem(atPath: target.path))?[.size] as? NSNumber)?.int64Value else { return nil }
        return PendingAttachment(name: res.lastPathComponent.isEmpty ? "file" : res.lastPathComponent, localPath: path, fileSize: sz, isLocalPathRef: sz > maxUploadBytes)
    }
    static func formattedByteSize(_ b: Int64) -> String {
        let mb = Double(b) / 1_048_576.0, p = Locale(identifier: "en_US_POSIX")
        if mb >= 1024.0 { return String(format: "%.2f GB", locale: p, mb / 1024.0) }
        if b >= 1_048_576 { return String(format: "%.1f MB", locale: p, mb) }
        return b >= 1024 ? String(format: "%.1f KB", locale: p, Double(b) / 1024.0) : "\(b) B"
    }
    static func partitionForOutbox(text: String, files: [URL], maxUploadBytes: Int64 = defaultMaxUploadBytes) -> (text: String, uploadPaths: [String]) {
        var parts = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? [] : [text], uploadPaths: [String] = []
        for u in files {
            if let a = from(url: u, maxUploadBytes: maxUploadBytes), a.isLocalPathRef { if !text.contains(a.localPath) { parts.append(a.inlineReferenceText) } }
            else { uploadPaths.append(u.path) }
        }
        return (parts.joined(separator: "\n\n"), uploadPaths)
    }
}
