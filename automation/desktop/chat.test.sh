#!/bin/sh
# Exercise the native editor and chat attribution on macOS without driving the owner's UI.
set -eu
cd "$(dirname "$0")/../.."
testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT INT TERM
for f in automation/desktop/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/ChatTests.swift" <<'SWIFT'
import AppKit; import Combine
import Foundation
import SQLite3
import SwiftUI
@main
struct ChatTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        let suite = "hive-chat-selection-tests-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let first = IdeStore(defaults: defaults, startPolling: false)
        let display = IdeStore(defaults: defaults, startPolling: false)
        display.tasks = [TaskItem(id: 42, title: "Review", status: "done", project: "", need: "", updated: 1, mode: "direct", agentRole: "worker")]
        display.selectedChat = 42
        display.log = IdeStore.entries([
            ["id": 1, "task_id": 42, "who": "session input", "text": "Setup…", "truncated": true],
            ["id": 2, "task_id": 42, "who": "model input", "text": "Review"],
            ["id": 3, "task_id": 42, "who": "agent", "text": "Earlier note"],
            ["id": 4, "task_id": 42, "who": "owner", "text": "Follow up"],
            ["id": 5, "task_id": 42, "who": "tool", "text": "Checked"],
            ["id": 6, "task_id": 42, "who": "agent", "text": "**Suggestions**\n- Point one"],
            ["id": 7, "task_id": 42, "who": "agent", "text": "Verified live"],
            ["id": 8, "task_id": 42, "who": "done", "text": "Verified live"],
            ["id": 9, "task_id": 42, "who": "done", "text": "Review complete"],
        ], inTask: true)
        precondition(display.workspaceReplies.map(\.id) == [7, 6, 3])
        // Logs keep all two-way agent replies intact and only deduplicate exact done echoes of an agent reply.
        precondition(display.executionLog.map(\.id) == [1, 3, 4, 5, 6, 7, 9])
        // Keep every unread reply since the owner's last message visible in chronological order so follow-ups never hide unread text.
        let split = IdeStore.splitWorkspaceReplies(log: display.log, replies: display.workspaceReplies)
        precondition(split.visible.map(\.id) == [6, 7] && split.earlier.map(\.id) == [3])
        precondition(display.log[0].fullInputPath == "/api/tasks/42/inputs/1" && !display.log.contains { $0.who == "model input" })
        precondition(display.log[0].inputLabel == "Agent instructions" && display.log[1].inputLabel == nil)
        display.tasks[0].agentRole = "external"
        precondition(display.workspaceReplies.isEmpty && display.executionLog == display.log)
        // Cache preserves hasOlder across session switches so Logs scrollback pagination never disappears.
        let cacheStore = IdeStore(defaults: defaults, startPolling: false)
        cacheStore.cacheLog(42, [["id": 100, "who": "owner", "text": "hi"]], hasOlder: true)
        cacheStore.resetRemoteChat(keepCached: 42)
        precondition(cacheStore.hasOlder == true)
        let proofTask = TaskItem(id: 99, title: "T", status: "done", project: "", need: "", updated: 1, toolCalls: 5, tokens: 1200, checksPassed: 2, checksFailed: 1)
        precondition(proofTask.proofStrip.items.count == 4 && proofTask.proofStrip.items.allSatisfy { !$0.contains("·") })
        // OwnerInlineMessageView read-only ChatTextView must wrap at full bubble width (not collapse to 44px vertical column).
        let ownerTV = ChatTextView(frame: NSRect(x: 0, y: 0, width: 532, height: 22))
        ownerTV.isEditable = false; ownerTV.isSelectable = true; ownerTV.drawsBackground = false
        ownerTV.baseFontSize = 14.5; ownerTV.textContainerInset = .zero; ownerTV.textContainer?.lineFragmentPadding = 0
        ownerTV.textContainer?.widthTracksTextView = false; ownerTV.isVerticallyResizable = false; ownerTV.isHorizontallyResizable = false
        ownerTV.lockReadOnlyWrap = true
        ownerTV.setEncodedText("Also another thing is that in the workspace when I send a message to the agent it should render full width cleanly.")
        ownerTV.textContainer?.containerSize = NSSize(width: 532, height: CGFloat.greatestFiniteMagnitude)
        ownerTV.layoutManager?.ensureLayout(for: ownerTV.textContainer!)
        let ownerRect = ownerTV.layoutManager!.usedRect(for: ownerTV.textContainer!)
        precondition(ownerRect.width > 300 && ownerRect.height < 90, "Owner bubble wrapped too narrowly: \(ownerRect)")
        let blocked = TaskItem(id: 43, title: "Connect device", status: "needs", project: "", need: "Connect your phone.", updated: 1, why: "Pairing needs USB.", workspaceDecision: true)
        precondition(blocked.homeHeading == "Connect your phone." && blocked.homeHeading == blocked.decisionPrompt)
        precondition(blocked.homeDetail != blocked.why)
        let threadA = UUID(), threadB = UUID()
        let names = IdeStore.parseTitles(Data("""
        {"id":"\(threadA)","thread_name":"Earlier name"}
        {"id":"\(threadB)","thread_name":"Second chat"}
        {"id":"\(threadA)","thread_name":"  Review findings  "}
        {"id":"\(threadB)","thread_name":" "}
        {"id":"unfinished"
        """.utf8))
        var external = TaskItem(id: 44, title: "Verify navigation", status: "working", project: "my-project", need: "", updated: 2,
                                sessionTitle: "Track requests", mode: "external", agentRole: "external", agentName: "codex:\(threadA.uuidString.lowercased())")
        external.applyChatName(from: names)
        precondition(external.homeHeading == "Review findings" && external.homeDetail == "Verify navigation")
        precondition(external.hiveTitle == "Track requests" && external.title == "Verify navigation")
        var secondChat = TaskItem(id: 45, title: "Another task", status: "needs", project: "my-project", need: "Which file?", updated: 3,
                                  mode: "external", agentRole: "external", agentName: "codex:\(threadB)")
        secondChat.applyChatName(from: names)
        precondition(secondChat.homeHeading == "Which file?" && secondChat.homeDetail == "Second chat")
        precondition(Set(BoardSession.grouped([secondChat, external]).map(\.title)) == ["Review findings", "Second chat"])
        var parentRow = display.tasks[0], child = blocked
        parentRow.agentName = external.agentName; child.parentTaskId = parentRow.id; child.status = "done"
        display.tasks = [external, parentRow, child, secondChat]; display.selectedChat = external.id
        precondition(display.sessions.count == 2 && display.subagents.map(\.taskId) == [child.id])
        display.tasks[2].status = "needs"
        precondition(display.sessions.count == 2 && display.subagents.count == 1)
        precondition(display.sessionTag(for: external)?.name == "my-project")
        display.projects = [ProjectItem(slug: "my-project", title: "My Project", path: "/work/My Project")]
        precondition(display.sessionTag(for: external) == SessionTag(name: "My Project", isFolder: true, detail: "/work/My Project"))
        external.applyChatName(from: [:])
        precondition(external.displayTitle == "Track requests")
        secondChat.agentName = "claude:\(threadA)"
        secondChat.applyChatName(from: names)
        precondition(secondChat.displayTitle == secondChat.title)
        secondChat.agentName = "codex:\(threadB)"; secondChat.agentRole = "worker"; secondChat.mode = "direct"
        secondChat.applyChatName(from: names)
        precondition(secondChat.localChatName == nil && display.sessionTag(for: blocked) == nil)
        first.provider = "claude"
        first.model = "chosen-claude"
        let reopened = IdeStore(defaults: defaults, startPolling: false)
        precondition(reopened.provider == "claude" && reopened.model == "chosen-claude", "Reopen must restore the last provider and model")
        reopened.provider = "codex"
        precondition(reopened.model.isEmpty, "A new provider must not inherit another provider's model")
        reopened.model = "chosen-codex"
        reopened.provider = "claude"
        precondition(reopened.model == "chosen-claude", "Switching back must restore that provider's model")
        reopened.model = ""
        let defaultModel = IdeStore(defaults: defaults, startPolling: false)
        precondition(defaultModel.provider == "claude" && defaultModel.model.isEmpty, "Explicit default model must also persist")
        defaults.set(["provider": "antigravity", "models": ["antigravity": "gemini-4-neon-high"], "updated": 1.0], forKey: "chat.selection")
        let normalizedAgy = IdeStore(defaults: defaults, startPolling: false)
        precondition(normalizedAgy.provider == "antigravity" && normalizedAgy.model == "gemini-4-neon", "Legacy Antigravity effort suffix must normalize to base model")
        normalizedAgy.providers = [ProviderInfo(id: "antigravity", label: "Antigravity", signedIn: true, defaultModel: "gemini-4-neon", defaultEffort: "medium")]
        normalizedAgy.models = ["antigravity": ["gemini-4-carbon", "gemini-4-neon"]]
        normalizedAgy.model = ""
        normalizedAgy.effort = "default"
        precondition(normalizedAgy.activeModel == "gemini-4-neon" && normalizedAgy.activeEffort == "medium", "Default model and effort must resolve to concrete server defaults")
        precondition(normalizedAgy.modelChoices == ["gemini-4-carbon", "gemini-4-neon"], "Model list must not duplicate the default model")
        precondition(Composer.modelOptionLabel("gemini-4-neon", defaultModel: "gemini-4-neon") == "gemini-4-neon (default)", "Default model option must show (default)")
        precondition(Composer.modelOptionLabel("gemini-4-carbon", defaultModel: "gemini-4-neon") == "gemini-4-carbon", "Non-default model option must stay plain")
        precondition(Composer.effortOptionLabel("medium", defaultEffort: "medium") == "Medium (default)", "Default effort option must show (default)")
        precondition(Composer.effortOptionLabel("xhigh", defaultEffort: "medium") == "Extra high", "Non-default effort option must stay plain")
        normalizedAgy.projects = [
            ProjectItem(slug: "a", title: "A", path: "/tmp/a"),
            ProjectItem(slug: "b", title: "B", path: "/tmp/b"),
        ]
        normalizedAgy.planning = true
        normalizedAgy.planningFolders = ["/tmp/a"]
        normalizedAgy.selectedChat = nil
        normalizedAgy.runTarget = "local"
        normalizedAgy.selectedProject = "b"
        precondition(!normalizedAgy.waiting, "Idle folder chat must not show loading spinner for another folder's pending request")
        normalizedAgy.selectedProject = "a"
        precondition(normalizedAgy.waiting, "Folder chat must show loading spinner when its own folder has a pending request")
        normalizedAgy.runTarget = "all"
        precondition(normalizedAgy.waiting, "Global Orchestrator chat must show loading spinner when any owner request is pending")
        let editor = ChatTextView()
        var sent = 0
        var lastSent = ""
        var allowSend = true
        editor.submit = { text in
            guard allowSend else { return false }
            sent += 1; lastSent = text; return true
        }
        editor.string = "first line"
        editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
        func enter(_ modifiers: NSEvent.ModifierFlags, keyCode: UInt16 = 36) -> NSEvent {
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0, windowNumber: 0, context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: keyCode)!
        }
        editor.keyDown(with: enter(.shift))
        precondition(editor.string == "first line\n", "Shift+Enter must insert a newline")
        precondition(sent == 0, "Shift+Enter must not send")
        allowSend = false
        editor.keyDown(with: enter([]))
        precondition(sent == 0 && editor.string == "first line\n", "Enter must NOT clear text when send returns false")
        allowSend = true
        editor.keyDown(with: enter([]))
        precondition(sent == 1 && lastSent == "first line\n", "Enter must pass live text and send once")
        precondition(editor.string.isEmpty, "Enter must clear the native editor immediately after accepted send")
        editor.string = "numpad send"
        editor.keyDown(with: enter([], keyCode: 76))
        precondition(sent == 2 && lastSent == "numpad send" && editor.string.isEmpty, "Numpad Enter must also send")
        let rows: [[String: Any]] = [
            ["who": "owner", "text": "Owner reply"],
            ["who": "orchestrator", "text": "Orchestrator instruction"],
            ["who": "hive", "text": "Hive status notice"],
            ["who": "session input", "text": "Original full instructions"],
            ["who": "model input", "text": "Worker turn input"],
        ]
        let entries = IdeStore.entries(rows, inTask: true)
        precondition(entries.count == 3 && !entries.contains { $0.who == "model input" || $0.who == "orchestrator" }, "Session instructions and hive notices stay visible while internal orchestrator and model input turns are hidden")
        precondition(entries[1].who == "hive" && entries[1].text == "Hive status notice", "Hive notices must stay visible without internal orchestrator rows")
        let defaultSourceTask = TaskItem(id: 991, title: "Default", status: "working", project: "", need: "", updated: 1)
        precondition(defaultSourceTask.sourceLabel == "Hive" && defaultSourceTask.harness == "Hive", "Non-external non-direct tasks must report Hive sourceLabel, never Orchestrator")
        precondition(display.sourceLabel(999999) == "Hive", "IdeStore.sourceLabel fallback must be Hive, never Orchestrator")
        // PendingMessage fixed createdAt timestamp & pollStartedAt race protection + RecentSendDedup 2.0s alignment
        precondition(RecentSendDedup.defaultWindow == 2.0, "RecentSendDedup default window must match Composer 2.0s")
        let tPoll0 = Date(timeIntervalSince1970: 1_700_000_000)
        let tSend1 = Date(timeIntervalSince1970: 1_700_000_001)
        let tPoll2 = Date(timeIntervalSince1970: 1_700_000_002)
        var pm = IdeStore.PendingMessage(id: -1, target: 42, folder: "", text: "Deploy now", createdAt: tSend1, sent: true, sentAt: tSend1)
        precondition(pm.createdAtMs == Int64(tSend1.timeIntervalSince1970 * 1000), "PendingMessage timestamp must stay fixed to creation time")
        precondition(!IdeStore.shouldClearPendingMessage(pm, target: 42, folder: "", pollStartedAt: tPoll0, after: 100, returnedRows: []), "In-flight pre-send poll returning empty delta must NOT wipe newly sent pending message")
        precondition(IdeStore.shouldClearPendingMessage(pm, target: 42, folder: "", pollStartedAt: tPoll0, after: 100, returnedRows: [["id": 101, "who": "owner", "text": "Deploy now"]]), "Poll returning matching server owner row must clear pending message")
        precondition(IdeStore.shouldClearPendingMessage(pm, target: 42, folder: "", pollStartedAt: tPoll2, after: 100, returnedRows: []), "Post-send poll started after sentAt may clear sent pending message")
        pm.sent = false
        precondition(!IdeStore.shouldClearPendingMessage(pm, target: 42, folder: "", pollStartedAt: tPoll2, after: 100, returnedRows: []), "Unsent pending message must stay visible until POST finishes or appears in server rows")
        let brief = String(repeating: "long worker instructions ", count: 100)
        let workerRows: [[String: Any]] = [
            ["who": "needs you", "text": "Approval needed. Needs: Please approve."],
            ["who": "worker", "text": "Task #530 (\(brief)) needs owner: Please approve."],
            ["who": "worker", "text": "A separate worker update"],
        ]
        let concise = IdeStore.entries(workerRows, inTask: true)
        precondition(concise.count == 2 && concise[0].who == "needs you" && concise[1].text == "A separate worker update", "Task chat must keep the meaningful need and separate updates without repeating the task brief")
        let newWorker = IdeStore.entries([["who": "hive", "text": "New task #42: Inspect", "task_id": 42, "task_title": "Inspect"]], inTask: false)
        precondition(newWorker[0].task == 42, "New worker must retain its chat link")
        for sid: String? in [nil, "existing-session"] {
            let args = IdeStore.localCliArgs(prov: "codex", text: "hello", cwd: "/tmp", mode: "build", effort: "xhigh", sid: sid, model: "gpt-6-astra")
            precondition(args.contains("gpt-6-astra"), "Model selection must reach new and resumed Codex turns")
            precondition(args.contains("model_reasoning_effort=\"xhigh\""), "Effort must reach new and resumed Codex turns")
        }
        for provider in ["claude", "antigravity"] {
            let args = IdeStore.localCliArgs(prov: provider, text: "hello", cwd: "/tmp", mode: "build", effort: "high", sid: "existing-session", model: "chosen-model")
            precondition(args.filter { $0 == "--model" }.count == 1, "Pass model exactly once")
            precondition(args.contains("chosen-model") && args.contains("high"), "Provider must receive model and effort")
        }
        precondition(Composer.mergeRestoredDraft("unsent", current: "") == "unsent", "Failed send must restore draft when composer is empty")
        precondition(Composer.mergeRestoredDraft("unsent", current: "next") == "unsent\nnext", "Failed send must preserve newly typed text")
        precondition(Composer.mergeRestoredDraft("", current: "next") == "next", "Empty failed draft must leave new text untouched")
        let formatted = Composer.formatMessage(draft: "Fix both of these", quotes: ["first point", "line one\n\nline two", "   "])
        precondition(formatted == "> first point\n\n> line one\n>\n> line two\n\nFix both of these", "Quoted selections must format as Markdown blockquotes before the reply")
        let qEditor = ChatTextView()
        qEditor.insertQuote("Install santa-2026.10.pkg")
        qEditor.insertText("do that yourself", replacementRange: qEditor.selectedRange())
        qEditor.insertQuote("Enroll iPhone")
        qEditor.insertText("then check status", replacementRange: qEditor.selectedRange())
        let inlineEncoded = qEditor.encodedText
        precondition(Composer.formatInlineMessage(inlineEncoded) == "> Install santa-2026.10.pkg\n\ndo that yourself\n\n> Enroll iPhone\n\nthen check status", "Inline quote pills must serialize in exact document order")
        let roundTrip = ChatTextView()
        roundTrip.setEncodedText(inlineEncoded + " now")
        precondition(roundTrip.encodedText == inlineEncoded + " now", "Voice/draft append must round-trip inline quote pills intact")
        precondition(Composer.extractQuote("> line one\n>\n> line two") == "line one\n\nline two", "Blockquote paragraphs must extract cleanly for display")
        precondition(Composer.extractQuote("plain reply") == nil, "Plain text must not be treated as a quote")
        let replyView = ReplyTextView(frame: NSRect(x: 0, y: 0, width: 400, height: 100))
        replyView.textStorage?.setAttributedString(Prose.attributed("Check **this part** carefully", code: false))
        let full = replyView.string as NSString
        let range = full.range(of: "this part")
        replyView.setSelectedRange(range)
        precondition(replyView.selectedSnippet == "this part", "Selected agent text must be extracted accurately")
        var quotedItems: [String] = []
        replyView.onQuote = { quotedItems.append($0) }
        replyView.replyToSelection()
        precondition(quotedItems == ["this part"] && replyView.selectedRange().length == 0, "Replying to selection must emit the quote and clear selection")
        let richMd = "# Report\n\nSummary text with [Open Rules](hive://knowledge?tab=rules).\n\n![QA shot](/api/files/999)\n\n```\nlet x = 1\n```"
        let richBlocks = RichOutcomeParser.parse(richMd)
        precondition(richBlocks.contains(.image("QA shot", "/api/files/999")), "RichOutcomeParser must parse evidence screenshots")
        precondition(richBlocks.contains(where: { if case let .document(d) = $0 { return d.contains("# Report") && d.contains("hive://knowledge?tab=rules") }; return false }), "RichOutcomeParser must coalesce prose, headings & links into continuous selectable document")
        precondition(richBlocks.contains(where: { if case let .document(d) = $0 { return d.contains("let x = 1") }; return false }), "RichOutcomeParser must preserve fenced code inside unified document")
        let builtRich = UnifiedMarkdownBuilder.build("# Report\n\nSummary with [Open Rules](hive://knowledge?tab=rules).")
        var hasHiveLink = false
        builtRich.enumerateAttribute(.link, in: NSRange(location: 0, length: builtRich.length)) { v, _, _ in
            if (v as? URL)?.absoluteString == "hive://knowledge?tab=rules" { hasHiveLink = true }
        }
        precondition(hasHiveLink, "UnifiedMarkdownBuilder must attach clickable hive:// links")
        let tblBlocks = Prose.parsedBlocks("Intro\n\n| Layer | Status |\n|---|---|\n| Mac | Fixed |\n| Web | Fixed |\n\nTail")
        precondition(tblBlocks.contains(.table(ProseTable(headers: ["Layer", "Status"], rows: [["Mac", "Fixed"], ["Web", "Fixed"]]))), "Prose.parsedBlocks must parse Markdown tables into structured ProseTable blocks")
        precondition(!Prose.formatTimestamp(1_797_835_000_000).isEmpty && Prose.formatTimestamp(0).isEmpty, "Prose.formatTimestamp must format non-zero timestamps for owner messages")
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/Volumes/Install Hive/Hive.app", home: "/Users/you"), "DMG bundle must self-install")
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/private/var/folders/x/AppTranslocation/123/d/Hive.app", home: "/Users/you"), "Translocated bundle must self-install")
        precondition(HiveInstance.shouldSelfInstall(bundlePath: "/Users/you/Downloads/Hive.app", home: "/Users/you"), "Downloads bundle must self-install")
        precondition(!HiveInstance.shouldSelfInstall(bundlePath: "/Applications/Hive.app", home: "/Users/you"), "Installed app must not self-install")
        precondition(!HiveInstance.shouldSelfInstall(bundlePath: "/tmp/Hive-backup.app", home: "/Users/you"), "Temp bundle must not overwrite /Applications/Hive.app")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: []) == .launch, "Single launch must proceed")
        precondition(HiveInstance.resolveDuplicate(replace: true, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .replaceExisting, "Explicit replace must terminate prior instance")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .focusExisting, "Duplicate launch of same binary must focus existing app")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.old/Contents/MacOS/HiveIDE"]) == .replaceExisting, "Canonical app must replace stale Hive.old instance")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/Applications/Hive.app", myExecutablePath: "/Applications/Hive.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.old/Contents/MacOS/HiveIDE", "/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .replaceExisting, "Canonical app must clean up mixed duplicate instances")
        precondition(HiveInstance.resolveDuplicate(replace: false, myBundlePath: "/tmp/Hive-test.app", myExecutablePath: "/tmp/Hive-test.app/Contents/MacOS/HiveIDE", otherExecutablePaths: ["/Applications/Hive.app/Contents/MacOS/HiveIDE"]) == .focusExisting, "Non-canonical bundle must defer to running /Applications/Hive.app")
        let lockFile = NSTemporaryDirectory() + "hive-lock-test-\(UUID().uuidString)/ide.lock"
        defer { try? FileManager.default.removeItem(atPath: (lockFile as NSString).deletingLastPathComponent) }
        let firstLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4242)
        precondition(firstLock.acquired && firstLock.fd >= 0, "First instance must acquire kernel flock")
        precondition((fcntl(firstLock.fd, F_GETFD) & FD_CLOEXEC) != 0, "Instance lock FD must set FD_CLOEXEC so child daemon never inherits it")
        let secondLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4243)
        precondition(!secondLock.acquired && secondLock.holderPid == 4242, "Second concurrent instance must see flock held by PID 4242")
        if secondLock.fd >= 0 { Darwin.close(secondLock.fd) }
        Darwin.close(firstLock.fd)
        let thirdLock = HiveInstance.tryAcquireInstanceLock(at: lockFile, pid: 4244)
        precondition(thirdLock.acquired && HiveInstance.readPid(from: thirdLock.fd) == 4244, "Lock must be immediately acquirable after previous holder exits")
        if thirdLock.fd >= 0 { Darwin.close(thirdLock.fd) }
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "") == "1.889", "Newer on-disk app version must trigger built-in update prompt")
        precondition(AppUpdateIndicator.pendingVersion(running: "1.889", disk: "1.889", dismissed: "") == nil, "Matching app version must not trigger update prompt")
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "1.889") == nil, "Dismissed version must stay hidden until a newer version lands")
        precondition(AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: false), "Closed Hive (no open window) may auto-relaunch in background")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: true, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: false), "Active Hive app must not interrupt the owner")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: true, voiceBusy: false, hasOpenWindow: false), "Focused Hive window must not auto-relaunch mid-interaction")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false, hasOpenWindow: true), "Open Hive window (even unfocused) must not auto-relaunch while user is using Hive")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: true, hasOpenWindow: false), "Active voice dictation must not be interrupted by update relaunch")
        let apr1 = ApprovalItem(id: "apr-1", taskId: 1, tool: "mac_shell", action: "git_push", summary: "Run on Mac: Push Git commits to remote (origin main).", targetApp: "", targetUrl: "", status: "pending", taskTitle: "Truncated prompt", detail: "git push origin main", canAlwaysAllow: false)
        precondition(apr1.cleanSummary == "Push Git commits to remote (origin main).", "Approval headline should strip noisy device prefix")
        let apr2 = ApprovalItem(id: "apr-2", taskId: 2, tool: "browser_click", action: "publish_action", summary: "Click \"Publish\" on creators.spotify.com", targetApp: "Safari", targetUrl: "https://creators.spotify.com/pod/show/x", status: "pending", taskTitle: "Podcast", detail: "https://creators.spotify.com/pod/show/x", canAlwaysAllow: false)
        precondition(apr2.cleanSummary == "Click \"Publish\" on creators.spotify.com", "Publish approval headline should stay crisp")
        precondition(MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: [.control, .option]), "Ctrl+Opt+Esc must trigger take back control")
        precondition(!MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: []), "Bare Esc must not trigger take back control")
        precondition(!MacControlIndicator.isTakeBackShortcut(keyCode: 53, flags: [.command]), "Cmd+Esc must not trigger take back control")
        let revokeTmp = NSTemporaryDirectory() + "hive-revoke-test-\(UUID().uuidString)"
        defer { try? FileManager.default.removeItem(atPath: revokeTmp) }
        MacControlIndicator.writeRevokeMarker(at: revokeTmp, nowMs: 123456789)
        precondition((try? String(contentsOfFile: revokeTmp, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)) == "123456789", "Revoke marker must persist timestamp")
        precondition(IdeStore.liveActivity(who: "thinking", text: "Checking Outlook rules", progress: "") == "Thinking: Checking Outlook rules", "Thinking dialogue must be formatted clearly")
        precondition(IdeStore.liveActivity(who: "tool-item", text: "{\"tool\":\"mac_input\",\"arguments\":{\"action\":\"click\"}}", progress: "") == "Running: mac_input(action=click)", "Tool activity must summarize current action")
        precondition(IdeStore.liveActivity(who: "", text: "", progress: "Inspecting preferences") == "Inspecting preferences", "Progress fallback must display when log is empty")
        let thinkingEntries = IdeStore.entries([["who": "thinking", "text": "Checking Outlook preferences"]], inTask: true)
        precondition(thinkingEntries.count == 1 && thinkingEntries[0].who == "thinking", "Thinking entries must stay visible in chat")
        precondition(HiveInstance.shouldStartInBackground(arguments: ["HiveIDE", "--background"]), "--background must start quietly in menu bar")
        precondition(HiveInstance.shouldStartInBackground(arguments: ["HiveIDE", "--replace"]), "--replace update relaunch must start quietly in menu bar")
        precondition(!HiveInstance.shouldStartInBackground(arguments: ["HiveIDE"]), "Direct user launch must open desktop window")
        func externalTask(_ id: Int, _ agentName: String) -> TaskItem {
            TaskItem(id: id, title: "Task #\(id)", status: "open", project: "", need: "", updated: 100, agentRole: "external", agentName: agentName)
        }
        let one = externalTask(10, "antigravity:conv-hive"), two = externalTask(11, "antigravity:conv-hive")
        let other = externalTask(12, "antigravity:conv-omni")
        precondition(one.groupKey == two.groupKey && one.groupKey != other.groupKey, "Only tasks from the same external session should share a group key")
        precondition(IdeStore.isVmConnected(nodeServer: "https://hive-edge.example.workers.dev", statusServer: "https://hive-edge.example.workers.dev", serverOnline: true, nodes: [], now: 1000), "Connected HTTPS Edge VM must report vmConnected=true")
        precondition(!IdeStore.isVmConnected(nodeServer: "http://127.0.0.1:8790", statusServer: "http://127.0.0.1:8790", serverOnline: true, nodes: [], now: 1000), "Local Mac server must report vmConnected=false")
        precondition(!IdeStore.isVmConnected(nodeServer: "https://hive-edge.example.workers.dev", statusServer: "https://hive-edge.example.workers.dev", serverOnline: false, nodes: [], now: 1000), "Offline VM must fall back to vmConnected=false")
        let calObj = ObjectItem(["id": 1, "kind": "calendar_sync", "title": "Cal", "summary": "2 upcoming events · 1 open reminder", "data": ["events": [["title": "A"]]]])
        precondition(calObj.summary == "2 upcoming events · 1 open reminder" && !calObj.summary.contains("("), "Data card summary must use clean server summary with zero NSArray dumps")
        let trObj = ObjectItem(["id": 2, "kind": "transcript", "title": "Hello", "data": ["text": "Hello world"]])
        precondition(trObj.summary.isEmpty && trObj.text == "Hello world", "Transcript cards must not duplicate text in summary")
        let parentT = TaskItem(id: 50, title: "Parent", status: "working", project: "p", need: "", updated: 200)
        let childT = TaskItem(id: 51, title: "Child", status: "done", project: "p", need: "", updated: 199, parentTaskId: 50)
        let handoffT = TaskItem(id: 52, title: "Handoff", status: "done", project: "p", need: "", updated: 198, handoffFrom: "antigravity:s1")
        let roleSubT = TaskItem(id: 53, title: "RoleSub", status: "done", project: "p", need: "", updated: 197, agentRole: "subagent")
        precondition(!parentT.isSubagentTask && childT.isSubagentTask && handoffT.isSubagentTask && roleSubT.isSubagentTask, "All subagent forms must be detected")
        precondition(BoardSession.grouped([parentT, childT, handoffT, roleSubT]).map(\.focus.id) == [50], "Subagent tasks must never enter Agents board or review queue")
        let subEntries = IdeStore.entries([["id": 9, "who": "subagent", "text": "{\"name\":\"CSS reviewer\",\"status\":\"working\",\"summary\":\"Checking styles\"}"]], inTask: true)
        precondition(subEntries.count == 1 && subEntries[0].text == "Subagent: CSS reviewer" && subEntries[0].stepKind == "subagent" && subEntries[0].stepBadge == "working" && subEntries[0].detail.contains("Checking styles"), "Subagent activity rows must format cleanly")
        let fileEntries = IdeStore.entries([["id": 10, "who": "files", "text": "{\"changes\":[{\"kind\":\"update\",\"path\":\"/var/lib/hive/work/pnp/lean/PnpLean/PortTour.lean\",\"added\":12,\"removed\":3}],\"id\":\"item_112\",\"status\":\"completed\",\"type\":\"file_change\"}"]], inTask: true)
        precondition(fileEntries.count == 1 && fileEntries[0].who == "tool" && fileEntries[0].text == "Edited PnpLean/PortTour.lean" && fileEntries[0].stepKind == "edit" && fileEntries[0].stepAdded == 12 && fileEntries[0].stepRemoved == 3 && !fileEntries[0].text.contains("{"), "Codex file_change JSON must format cleanly as an edit step with +/- counts")
        let subMeta = SubagentItem(["id": "u-1", "kind": "inner", "name": "Hubble", "status": "done", "model": "gpt-6.3-astra", "effort": "max", "has_history": true])
        precondition(subMeta.model == "gpt-6.3-astra" && subMeta.effort == "max" && subMeta.hasHistory, "SubagentItem must preserve model, effort, and hasHistory")
        let sortedSubs = SubagentItem.sorted([SubagentItem(["id": "done-new", "status": "done", "updated": 9000]), SubagentItem(["id": "work-old", "status": "working", "updated": 1000]), SubagentItem(["id": "err-mid", "status": "error", "updated": 8000]), SubagentItem(["id": "run-new", "status": "running", "updated": 5000]), SubagentItem(["id": "wait-q", "status": "queued", "updated": 7000])])
        precondition(sortedSubs.map(\.id) == ["run-new", "work-old", "err-mid", "wait-q", "done-new"], "Subagent sort rank must order owner-waiting(0) < working(1) < error(2) < parent/harness/queued(3) < done(4)")
        let subTmp = FileManager.default.temporaryDirectory.appendingPathComponent("hive-sub-swift-\(ProcessInfo.processInfo.processIdentifier)"), agyLogs = subTmp.appendingPathComponent(".gemini/antigravity-cli/brain/parent-swift-1/.system_generated/logs")
        try? FileManager.default.removeItem(at: subTmp); try! FileManager.default.createDirectory(at: agyLogs, withIntermediateDirectories: true)
        let longSubPrompt = "Verify live mobile results grid and donations UX across all breakpoints:" + String(repeating: " detail", count: 80)
        try! ("{\"type\":\"PLANNER_RESPONSE\",\"tool_calls\":[{\"name\":\"invoke_subagent\",\"args\":{\"Role\":\"Live Donations QA Verifier\",\"Prompt\":\"\(longSubPrompt)\",\"Model\":\"flash\"}}]}\n{\"type\":\"GENERIC\",\"content\":\"Created At: now\\nCreated the following subagent:\\n{\\n  \\\"conversationId\\\": \\\"child-swift-77\\\"\\n}\"}\n").write(to: agyLogs.appendingPathComponent("transcript_full.jsonl"), atomically: true, encoding: .utf8)
        let tempSub = SubagentItem(["id": "sub-deadbeef", "kind": "inner", "name": "Live Donations QA Verifier", "status": "working", "prompt": String(longSubPrompt.prefix(399)) + "…", "summary": "Checked mobile viewport"])
        let resolvedSub = IdeStore.resolveLocalSubagent(tempSub, parentAgent: "antigravity:parent-swift-1", home: subTmp.path)
        precondition(resolvedSub.kind == "antigravity" && resolvedSub.id == "child-swift-77" && resolvedSub.prompt == longSubPrompt, "Local subagent resolver must resolve temp ID to real UUID and untruncated prompt")
        let subHist = IdeStore.entries(IdeStore.mergeSubagentLog(local: [["id": 1, "who": "owner", "text": longSubPrompt], ["id": 2, "who": "tool", "text": "{\"tool\":\"read_file\",\"arguments\":{\"Path\":\"src/App.svelte\"}}"], ["id": 3, "who": "worker", "text": "Confirmed 0px overflow."]], server: [["id": 1, "who": "owner", "text": String(longSubPrompt.prefix(399)) + "…"]], sub: tempSub, extraPrompt: resolvedSub.prompt), inTask: true)
        precondition(subHist.count == 3 && subHist[0].who == "owner" && subHist[0].text == longSubPrompt && subHist[1].who == "tool" && subHist[1].text.contains("App.svelte") && subHist[2].text == "Confirmed 0px overflow.", "Subagent history must render full prompt, tool calls, and replies")
        let dbOnly = IdeStore.mergeSubagentLog(local: [], server: [["id": 1, "who": "owner", "text": String(longSubPrompt.prefix(399)) + "…"]], sub: tempSub, extraPrompt: resolvedSub.prompt)
        precondition(dbOnly.count == 2 && (dbOnly[0]["text"] as? String) == longSubPrompt && (dbOnly[1]["text"] as? String) == "Checked mobile viewport", "DB-only fallback must upgrade truncated prompt and include summary")
        try? FileManager.default.removeItem(at: subTmp)
        let gpApproval = ApprovalItem(id: "ap-gp", taskId: 1, tool: "mac_shell", action: "git_push", summary: "Push", targetApp: "", targetUrl: "", status: "pending", taskTitle: "Audit", detail: "git push origin audit/foo")
        precondition(!gpApproval.canAlwaysAllow, "git_push approvals must always require explicit Approve once")
        let guardrailRule = RuleItem.parse(["id": 77, "text": "Never force-push main", "scope": "", "hits": 4, "exposures": 18, "acks": 0, "enforcement_mode": "negative_guardrail", "unused_noise": false])
        precondition(guardrailRule.isGuardrail && guardrailRule.exposures == 18 && guardrailRule.acks == 0 && !guardrailRule.unusedNoise, "RuleItem must parse negative_guardrail telemetry")
        let activeRule = RuleItem.parse(["id": 78, "text": "Run tests", "scope": "", "hits": 5, "acks": 3, "unused_noise": false])
        precondition(!activeRule.isGuardrail && activeRule.enforcementMode == "active_guidance" && activeRule.exposures == 5 && activeRule.acks == 3, "RuleItem must fall back exposures to hits and default enforcement_mode")
        let noisyRule = RuleItem.parse(["id": 79, "text": "Prefer tabs", "scope": "", "exposures": 20, "acks": 0, "enforcement_mode": "active_guidance", "unused_noise": true])
        precondition(noisyRule.unusedNoise && !noisyRule.isGuardrail && noisyRule.exposures == 20, "RuleItem must parse unused_noise flag")
        let opFact = Fact(id: 1, section: "Facts", key: "approval style", value: "ask first", group: "", origin: .empty, category: "operating_style", exposures: 12, acks: 4)
        let bioFact = Fact(id: 2, section: "Facts", key: "hometown", value: "Portland", group: "", origin: .empty, category: "biography")
        let fallbackFact = Fact(id: 4, section: "Facts", key: "misc", value: "tea", group: "", origin: .empty)
        let contactFact = Fact(id: 3, section: "Contacts", key: "Alex", value: "teammate", group: "Club", origin: .empty, category: "people_orgs", exposures: 3, acks: 1)
        precondition(opFact.domain == "operating_style" && opFact.acks == 4 && opFact.exposures == 12, "Fact must honor explicit operational category and utility counters")
        precondition(bioFact.domain == "biography" && fallbackFact.domain == "general" && contactFact.domain == "contacts", "Fact must trust server categories without closed allowlists and preserve Contacts section")
        let tIdle = MacControlIndicator.transition(wasActive: false, deadline: nil, now: 1000)
        precondition(!tIdle.active && !tIdle.showToast, "Never show 'You can use your Mac again' toast when Mac was never taken over")
        let tExpiredIdle = MacControlIndicator.transition(wasActive: false, deadline: 900, now: 1000)
        precondition(!tExpiredIdle.active && !tExpiredIdle.showToast, "Expired deadline while inactive must stay silent")
        let tStart = MacControlIndicator.transition(wasActive: false, deadline: 1100, now: 1000)
        precondition(tStart.active && tStart.showToast, "Future deadline must activate takeover indicator")
        let tRelease = MacControlIndicator.transition(wasActive: true, deadline: nil, now: 1000)
        precondition(!tRelease.active && tRelease.showToast, "Real active->inactive release must show 'You can use your Mac again' once")
        let tQuietRelease = MacControlIndicator.transition(wasActive: true, wasQuiet: true, deadline: nil, now: 1000)
        precondition(!tQuietRelease.active && !tQuietRelease.showToast, "Quiet app-targeted native input expiry must hide banner cleanly without spamming release toast")
        let sigFull = MacControlIndicator.parseSignal("1900000000.5|full|Installer — Setup pkg"), sigApp = MacControlIndicator.parseSignal("1900000000.5|app|System Settings")
        precondition(sigFull.deadline == 1900000000.5 && !sigFull.quiet && sigFull.label == "Installer — Setup pkg", "Control signal must preserve exact takeover task label")
        precondition(sigApp.deadline == nil && sigApp.quiet, "Background app control signal must never activate the floating mouse/keyboard takeover banner")
        let stripped = IdeStore.entries([
            ["id": 201, "who": "agent", "text": "Short answer first: done.\n{\"done\":false,\"need\":\"Pick A\",\"outcome\":\"ok\",\"reply\":\"Short answer first: done.\"}"],
            ["id": 202, "who": "agent", "text": "Short answer first: done."]
        ], inTask: true)
        precondition(stripped.count == 1 && stripped[0].text == "Short answer first: done.", "Trailing end_turn JSON must be stripped and duplicate reply collapsed")
        precondition(first.page == .agents, "Agents must be the default home tab without a standalone Ideas panel")
        let doneTask = TaskItem(id: 901, title: "Finished build", status: "done", project: "", need: "", updated: 5000)
        first.tasks = [doneTask]
        precondition(!first.isDoneReviewed(doneTask), "Newly completed session must surface in Ready to Review before explicit archive")
        first.open(task: doneTask.id)
        precondition(!first.isDoneReviewed(doneTask), "Simply opening a finished session to read it must NEVER silently bury it in Finished")
        first.show(.agents)
        let syncedDone = TaskItem(id: 903, title: "Reviewed on web", status: "done", project: "", need: "", updated: 5000, reviewedAt: 5000)
        precondition(first.isDoneReviewed(syncedDone), "Server-synced reviewedAt >= updated must mark done task reviewed across devices")
        var changed = syncedDone
        changed.reviewedAt = 4999
        precondition(!first.isDoneReviewed(changed))
        changed.reviewedAt = 0
        precondition(!first.isDoneReviewed(changed))
        let bgSync = TaskItem(id: 902, title: "Index My Life (Incremental Sync)", status: "done", project: "", need: "", updated: 5000)
        precondition(bgSync.isBackgroundService && !doneTask.isBackgroundService, "Incremental Index My Life sync runs must be flagged as background services so they stay out of Ready to Review")
        first.selectedChat = 1077
        first.loadedTask = TaskItem(id: 1077, title: "Older archived session", status: "done", project: "", need: "", updated: 4000)
        precondition(first.task?.id == 1077 && first.task?.title == "Older archived session", "Opening an older session outside /api/state must resolve via loadedTask instead of falling back to Agents home")
        let deskBeh = AppDelegate.desktopCollectionBehavior(from: [.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace])
        precondition(deskBeh.contains(.managed) && deskBeh.contains(.fullScreenPrimary) && !deskBeh.contains(.fullScreenAuxiliary) && !deskBeh.contains(.canJoinAllSpaces) && !deskBeh.contains(.moveToActiveSpace), "Main Hive window must stay on normal Desktop Spaces, never floating over fullscreen apps")
        precondition(AppDelegate.targetActivationPolicy(hasVisibleMainWindow: false) == .accessory && AppDelegate.targetActivationPolicy(hasVisibleMainWindow: true) == .regular, "Closing or Cmd+Q to menu bar must switch activationPolicy to .accessory; reopening restores .regular")
        precondition(AppDelegate.needsFullScreenExitBeforeHide(styleMask: [.titled, .fullScreen]) && !AppDelegate.needsFullScreenExitBeforeHide(styleMask: [.titled]), "Fullscreen windows must exit native fullscreen before hiding so Mission Control never keeps a stuck black Fullscreen Space")
        precondition(AppDelegate.activationDelay(wasAccessory: true) > 0 && AppDelegate.activationDelay(wasAccessory: false) == 0, "Reopening from .accessory must wait for WindowServer .regular transition before presenting window")
        // Clipboard image paste: screenshots & browser Copy Image attach as PNG, while rich-text/Excel/plain URLs stay text.
        let pb = NSPasteboard.withUniqueName()
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let pngData = rep.representation(using: .png, properties: [:])!
        pb.clearContents(); pb.setData(pngData, forType: .png)
        var pastedFiles: [URL] = []
        let pasteBox = ChatTextView()
        pasteBox.attach = { pastedFiles.append($0) }
        precondition(pasteBox.accepts(pb) && ChatTextView.shouldAttachImage(from: pb, forPaste: true), "Raw PNG screenshot on clipboard must be accepted for Cmd+V paste")
        precondition(pasteBox.attachFromPasteboard(pb, forPaste: true) && pastedFiles.count == 1 && pastedFiles[0].pathExtension == "png", "Pasting PNG screenshot must attach saved PNG file")
        try? FileManager.default.removeItem(at: pastedFiles[0])
        pb.clearContents(); pb.setData(pngData, forType: .png); pb.setString("https://example.com/pic.png", forType: .string)
        precondition(ChatTextView.shouldAttachImage(from: pb, forPaste: true), "Browser Copy Image (PNG + URL string) must attach image")
        pb.clearContents(); pb.setData(pngData, forType: .tiff); pb.setString("Cell A1", forType: .string); pb.setString("{\\rtf1 Cell A1}", forType: .rtf)
        precondition(!ChatTextView.shouldAttachImage(from: pb, forPaste: true), "Rich text / spreadsheet copy with TIFF preview must paste text, not hijack as image")
        pb.clearContents(); pb.setString("https://example.com", forType: .string)
        precondition(!pasteBox.accepts(pb), "Plain web URL without file/image must not be intercepted as attachment")
        pb.releaseGlobally()
        precondition(VoiceEngine.isCancelKey(keyCode: 53, flags: []) && !VoiceEngine.isCancelKey(keyCode: 53, flags: [.control, .option]) && !VoiceEngine.isCancelKey(keyCode: 36, flags: []), "Bare Esc must cancel dictation/QuickBar without clobbering Ctrl+Opt+Esc")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 1.0, transcribing: false, armed: false) == .cancel, "Short <3s recording cancels immediately on Esc")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 41.0, transcribing: false, armed: false) == .armConfirm, "Long >=3s recording must NOT silently discard on first accidental Esc")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 41.0, transcribing: false, armed: true) == .cancel, "Second Esc within confirm window discards recording")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false) == .cancel, "Esc must cancel active transcription immediately")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: true) == .cancel, "Esc must cancel active transcription regardless of armed flag")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 1.0, transcribing: false, armed: false, hasFloatingOverlay: true) == .dismissOverlay, "Floating overlay above active recording must be dismissed first without cancelling voice")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false, hasFloatingOverlay: true) == .dismissOverlay, "Floating overlay above active transcription must be dismissed first without cancelling voice")
        // Silence detection: reject zero/low-energy/short/single-click clips before launching transcription while preserving soft real speech.
        precondition(VoiceEngine.isSilentAudio(samples: [Int16](repeating: 0, count: 32_000)), "2s digital silence must be detected as silent")
        precondition(VoiceEngine.isSilentAudio(samples: [Int16](repeating: 140, count: 32_000)), "2s low room-noise floor must be detected as silent")
        precondition(VoiceEngine.isSilentAudio(samples: [Int16](repeating: 6000, count: 4_000)), "Short <0.35s tap must be detected as silent")
        var clickOnly = [Int16](repeating: 60, count: 32_000)
        for i in 1000..<1250 { clickOnly[i] = 2400 } // single <20ms click impulse
        precondition(VoiceEngine.isSilentAudio(samples: clickOnly), "Single click impulse in silence must be detected as silent")
        var softSpeech = [Int16](repeating: 40, count: 16_000)
        for i in 2000..<6000 { softSpeech[i] = Int16(sin(Double(i) * 0.12) * 850.0) } // 250ms soft speech
        precondition(!VoiceEngine.isSilentAudio(samples: softSpeech), "Real soft speech must NEVER be rejected as silent")
        let shortCaps = VoiceEngine.transcriptionTimeouts(durationSeconds: 3.0)
        let longCaps = VoiceEngine.transcriptionTimeouts(durationSeconds: 90.0)
        precondition(shortCaps.noPartialSeconds == 6.0 && shortCaps.maxSeconds == 28.0 && longCaps.maxSeconds == 75.0, "Timeouts must survive CPU contention without killing Parakeet mid-decode")
        precondition(VoiceEngine.overallTranscriptionBudget(durationSeconds: 3.0) == 35.0 && VoiceEngine.perChunkTranscriptionBudget(durationSeconds: 35.0) <= 95.0 && VoiceEngine.overallTranscriptionBudget(durationSeconds: 240.0) >= 600.0, "Short clips and chunked long recordings must have generous CPU-contention-proof budgets")
        // stationary elevated room/fan noise floor (~0.024 RMS, zero syllabic modulation) must fast-reject as silent, while modulated speech over noise passes:
        var fanNoise = [Int16](repeating: 0, count: 32_000)
        var lcg: UInt64 = 0x9E3779B97F4A7C15
        for i in 0..<fanNoise.count {
            lcg = lcg &* 6364136223846793005 &+ 1442695040888963407
            let u1 = Double((lcg >> 32) & 0xFFFF) / 65535.0 - 0.5
            lcg = lcg &* 6364136223846793005 &+ 1442695040888963407
            let u2 = Double((lcg >> 32) & 0xFFFF) / 65535.0 - 0.5
            fanNoise[i] = Int16((u1 + u2) * 1900.0)
        }
        precondition(VoiceEngine.isSilentAudio(samples: fanNoise), "Steady elevated room/fan noise without speech modulation must be detected as silent")
        var speechOverNoise = fanNoise
        for i in 6_000..<14_000 {
            let env = 0.55 + 0.45 * sin(Double(i) * 0.0025)
            let v = Int32(speechOverNoise[i]) + Int32(sin(Double(i) * 0.14) * 3200.0 * env)
            speechOverNoise[i] = Int16(max(-32000, min(32000, v)))
        }
        precondition(!VoiceEngine.isSilentAudio(samples: speechOverNoise), "Speech modulated above room noise floor must never be rejected as silent")
        // WAV file silence detection + Esc state transitions (.transcribing -> .idle) + overlay priority above active voice:
        func writeTestWav(_ samples: [Int16], to url: URL) {
            var b = Data("RIFF".utf8)
            var riff = UInt32(36 + samples.count * 2).littleEndian; b.append(Data(bytes: &riff, count: 4))
            b.append(Data("WAVEfmt ".utf8))
            var fmt = UInt32(16).littleEndian; b.append(Data(bytes: &fmt, count: 4))
            var pcm = UInt16(1).littleEndian, ch = UInt16(1).littleEndian; b.append(Data(bytes: &pcm, count: 2)); b.append(Data(bytes: &ch, count: 2))
            var sr = UInt32(16_000).littleEndian, br = UInt32(32_000).littleEndian; b.append(Data(bytes: &sr, count: 4)); b.append(Data(bytes: &br, count: 4))
            var ba = UInt16(2).littleEndian, bps = UInt16(16).littleEndian; b.append(Data(bytes: &ba, count: 2)); b.append(Data(bytes: &bps, count: 2))
            b.append(Data("data".utf8))
            var ds = UInt32(samples.count * 2).littleEndian; b.append(Data(bytes: &ds, count: 4))
            samples.withUnsafeBytes { b.append(contentsOf: $0) }
            try? b.write(to: url)
        }
        let silentWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-silent-\(UUID().uuidString).wav")
        let emptyWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-empty-\(UUID().uuidString).wav")
        let speechShortWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-speech-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: silentWav); try? FileManager.default.removeItem(at: emptyWav); try? FileManager.default.removeItem(at: speechShortWav) }
        writeTestWav([Int16](repeating: 0, count: 32_000), to: silentWav)
        writeTestWav([], to: emptyWav)
        var shortSpeechSamples = [Int16](repeating: 30, count: 8_000) // 0.5s (<0.6s) with clear speech burst
        for i in 1_000..<5_500 { shortSpeechSamples[i] = Int16(sin(Double(i) * 0.13) * 1600.0) }
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        precondition(VoiceEngine.isSilentAudio(wavURL: silentWav) && VoiceEngine.isSilentAudio(wavURL: emptyWav) && !VoiceEngine.hasSpeechEnergy(wavURL: silentWav), "Silent and empty WAV files must short-circuit before transcription")
        let ve = VoiceEngine(loadHistory: false)
        // silent & empty WAVs must fast-exit in <50ms without calling STT backend or sticking in .transcribing:
        final class BackendCalls: @unchecked Sendable { let lock = NSLock(); var n = 0; func bump() { lock.withLock { n += 1 } }; var count: Int { lock.withLock { n } } }
        let backendCalls = BackendCalls()
        var silentDone = false, silentMs = 0.0, emptyMs = 0.0
        Task {
            let t0 = ProcessInfo.processInfo.systemUptime
            await ve.transcribeFileForControl(silentWav, destination: .composer) { _, _ in backendCalls.bump(); return ("unexpected", false) }
            silentMs = (ProcessInfo.processInfo.systemUptime - t0) * 1000.0
            let t1 = ProcessInfo.processInfo.systemUptime
            await ve.transcribeFileForControl(emptyWav, destination: .quickBar) { _, _ in backendCalls.bump(); return ("unexpected", false) }
            emptyMs = (ProcessInfo.processInfo.systemUptime - t1) * 1000.0
            silentDone = true
        }
        let silentWaitLimit = Date().addingTimeInterval(0.5)
        while !silentDone && Date() < silentWaitLimit { RunLoop.main.run(until: Date().addingTimeInterval(0.002)) }
        precondition(silentDone && backendCalls.count == 0 && ve.phase == .idle && ve.target == nil && silentMs < 250.0 && emptyMs < 250.0, "Silent/empty WAV must fast-exit <250ms to .idle without invoking STT (silent=\(silentMs)ms empty=\(emptyMs)ms)")
        // whitespace-only STT output and stalled backend timeout must both reset cleanly to .idle:
        var wsDone = false
        Task {
            await ve.transcribeFileForControl(speechShortWav, destination: .composer) { _, _ in ("   \n\t  ", false) }
            wsDone = true
        }
        while !wsDone && Date() < Date().addingTimeInterval(0.5) { RunLoop.main.run(until: Date().addingTimeInterval(0.002)) }
        precondition(wsDone && ve.phase == .idle && ve.target == nil, "Whitespace-only transcript must reset cleanly to .idle")
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        var stallFinished = false
        let tStall0 = ProcessInfo.processInfo.systemUptime
        Task {
            await ve.transcribeFileForControl(speechShortWav, destination: .dictate, maxBudgetOverride: 0.08) { _, _ in
                try? await Task.sleep(for: .seconds(5.0))
                return ("never", false)
            }
            stallFinished = true
        }
        let stallLimit = Date().addingTimeInterval(0.8)
        while !stallFinished && Date() < stallLimit { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        precondition(stallFinished && (ProcessInfo.processInfo.systemUptime - tStall0) < 0.6 && ve.phase == .idle && ve.target == nil, "Bounded watchdog timeout must preemptively abort stalled STT backend and reset cleanly to .idle")
        // Esc during live async .transcribing across surfaces cancels in-flight task, bumps sessionGeneration, drops late callbacks, and resets to .idle:
        writeTestWav(shortSpeechSamples, to: speechShortWav)
        QuickBar.shared.text = ""
        let genBefore = ve.sessionGeneration
        var inflightExited = false
        Task {
            await ve.transcribeFileForControl(speechShortWav, destination: .quickBar) { _, _ in
                try? await Task.sleep(for: .seconds(2.5))
                return ("stale late words", false)
            }
            inflightExited = true
        }
        let waitTranscribing = Date().addingTimeInterval(2.0)
        while ve.phase != .transcribing && Date() < waitTranscribing { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(ve.phase == .transcribing && ve.isTranscribing && ve.target == .quickBar, "VoiceEngine must enter .transcribing before Esc press")
        let genDuringTranscribing = ve.sessionGeneration
        precondition(genDuringTranscribing > genBefore && ve.handleEscape(eventTimestamp: 4242.0), "Esc during .transcribing must immediately cancel and consume key event")
        precondition(ve.phase == .idle && ve.target == nil && !ve.isActive && ve.sessionGeneration > genDuringTranscribing, "Esc during .transcribing must immediately bump sessionGeneration and reset to .idle")
        // Cancelled Task.sleep wakes immediately; pump RunLoop until backend task unwinds and verify stale callback is 100% dropped:
        let unwindLimit = Date().addingTimeInterval(1.0)
        while !inflightExited && Date() < unwindLimit { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(inflightExited && QuickBar.shared.text.isEmpty && ve.lastTranscript.isEmpty && !ve.applyTranscriptionResultIfCurrent("stale direct callback", destination: .quickBar, generation: genDuringTranscribing, persistHistory: false) && QuickBar.shared.text.isEmpty, "Late callback with pre-Esc sessionGeneration must be dropped and never inject stale text")
        // Esc across ALL non-idle dictation phases (.starting, .transcribing, .retry, .notice, .micDenied, .relaunchNeeded, .manual, .done) across all targets must cancel to .idle:
        for (surf, ph) in [
            (VoiceEngine.Target.dictate, VoiceEngine.Phase.transcribing),
            (.composer, .starting),
            (.quickBar, .retry(speechShortWav, .quickBar)),
            (.dictate, .notice("Server voice not set up")),
            (.composer, .micDenied),
            (.dictate, .relaunchNeeded),
            (.dictate, .manual("saved")),
            (.dictate, .done("Pasted"))
        ] {
            let g0 = ve.sessionGeneration
            ve.setPhaseForControl(target: surf, phase: ph)
            precondition(ve.isActive && ve.handleEscape(), "Esc must cancel non-idle phase \(ph) on surface \(surf)")
            precondition(ve.phase == .idle && ve.target == nil && !ve.isActive && ve.sessionGeneration > g0, "Esc on \(ph) must reset to .idle and increment sessionGeneration")
        }
        // Passive non-dismissible HUD panels must conform to VoiceOverlayExemptPanel so they never hijack Esc above active transcription:
        let exemptChecks: [AnyObject] = [
            ApprovalHUDPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true),
            UpdateIndicatorPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true),
            MacControlPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        ]
        precondition(exemptChecks.allSatisfy { $0 is VoiceOverlayExemptPanel }, "Passive HUD panels must conform to VoiceOverlayExemptPanel so Esc always reaches active VoiceEngine transcription")
        let pendingTimeout = DispatchWorkItem {}
        ve.setPhaseForControl(target: .composer, phase: .transcribing, pendingTimeout: pendingTimeout)
        precondition(ve.phase == .transcribing && ve.isTranscribing && ve.isActive)
        // Overlay priority: Esc while a modal/floating overlay is open above active transcription dismisses ONLY the overlay.
        var overlayDismissed = 0
        let modalId = UUID()
        OverlayEscapeStack.shared.registerModal(id: modalId) { overlayDismissed += 1 }
        precondition(ve.handleEscape(), "Esc with overlay open must consume key event")
        precondition(overlayDismissed == 1 && ve.phase == .transcribing && ve.isTranscribing && !pendingTimeout.isCancelled, "First Esc must dismiss ONLY topmost overlay and keep active transcription untouched")
        // Second Esc (no overlay remaining) cancels transcription immediately -> .idle and invalidates timeout work items.
        precondition(ve.handleEscape(), "Esc with no overlay open must cancel active transcription")
        precondition(ve.phase == .idle && ve.target == nil && !ve.isTranscribing && !ve.isRecording && !ve.isActive && pendingTimeout.isCancelled, "Esc during .transcribing must reset immediately to .idle and cancel timeouts")
        // Same overlay priority for active recording (.listening) with a QuickBar floating overlay above it:
        ve.setPhaseForControl(target: .dictate, phase: .listening(Date()))
        var quickBarDismissed = 0
        precondition(OverlayEscapeStack.shared.dismissTopmostOverlay(quickBarVisible: true, quickBarWindow: nil, dismissQuickBar: { quickBarDismissed += 1 }, voiceTarget: ve.target), "Open QuickBar above dictation recording must be dismissed first on Esc")
        precondition(quickBarDismissed == 1 && ve.isListening && ve.isActive, "Dismissing accidental Fn+Shift QuickBar must NOT cancel underlying active recording")
        ve.cancelAll()
        precondition(ve.phase == .idle && ve.target == nil && !ve.isRecording, "cancelAll() must reset recording cleanly to .idle")
        precondition(QuickBar.resolveFnShift(visible: false, quickBarListening: false, anyListening: false) == .openAndListen, "1st Fn+Shift opens QuickBar and listens")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: true, anyListening: true) == .finishAndSubmit, "2nd Fn+Shift while QuickBar listens finishes and auto-submits")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: true) == .stopDictation, "Fn+Shift while other dictation records must stop dictation, never hide QuickBar")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: false) == .hide, "Fn+Shift when QuickBar is idle hides it")
        let qbBody = QuickBar.sessionPayload(prompt: "What should I eat?", frontApp: "Safari", provider: "codex", model: "", effort: "high", mode: "build")
        precondition(QuickBar.sessionEndpoint == "/api/sessions" && qbBody["prompt"] as? String == "What should I eat?" && qbBody["node"] as? String == "quickbar", "QuickBar must start a visible direct session via /api/sessions")
        // Draft isolation across Home <-> Task switches & failed send restoration: never lose or bleed drafts between composes.
        let draftSuite = "hive-draft-isolation-\(UUID().uuidString)"
        let draftDefaults = UserDefaults(suiteName: draftSuite)!
        defer { draftDefaults.removePersistentDomain(forName: draftSuite) }
        let ds = IdeStore(defaults: draftDefaults, startPolling: false)
        ds.input = "Home draft stays on home"
        precondition(ds.activeDraftKey == "chat:new" && ds.draft(for: "chat:new") == "Home draft stays on home", "Home composer draft must persist under chat:new")
        ds.open(task: 1325)
        precondition(ds.activeDraftKey == "chat:1325" && ds.input == "", "Opening task must load task draft without carrying Home draft into task")
        ds.input = "Task 1325 draft"
        ds.openHive()
        precondition(ds.activeDraftKey == "chat:new" && ds.input == "Home draft stays on home", "Returning to Hive Home must swap input back to chat:new and never bleed task text")
        ds.restoreFailedDraft("Failed task msg", forKey: "chat:1325")
        precondition(ds.input == "Home draft stays on home" && ds.draft(for: "chat:1325").contains("Failed task msg"), "Failed task send must restore into chat:1325 only, never into Home composer")
        ds.clearDraftNow("chat:1325")
        precondition(ds.draft(for: "chat:1325").isEmpty && (ds.uiDraftTimestamps["chat:1325"] ?? 0) > 0, "Clearing a sent draft must immediately drop it and record a timestamp tombstone")
        // Persistent per-session draft attachments across Home <-> Task switches.
        let tmpImg = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-draft-img-\(UUID().uuidString).png")
        try? Data([0x89, 0x50, 0x4E, 0x47]).write(to: tmpImg)
        defer { try? FileManager.default.removeItem(at: tmpImg) }
        ds.open(task: 1325)
        ds.addDraftFile(tmpImg, forKey: ds.activeDraftKey)
        precondition(ds.files(for: "chat:1325") == [tmpImg], "Session attachment must persist under chat:<id>")
        ds.openHive()
        precondition(ds.files(for: "chat:new").isEmpty && ds.files(for: "chat:1325") == [tmpImg], "Navigating to Home must keep session attachments intact without leaking onto Home")
        ds.open(task: 1325)
        precondition(ds.files(for: ds.activeDraftKey) == [tmpImg], "Returning to session must restore attached photo")
        // Inline Workspace element, image, file, and folder chips all embed inside ChatTextView just like @Quote and extract cleanly.
        let elRef = WorkspaceElementRef(label: "Save Draft", selector: "#save-btn", tag: "button", text: "Save Draft", frameHref: "", cropPath: tmpImg.path)
        let tmpImg2 = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-draft-img2-\(UUID().uuidString).png")
        try? Data([0x89, 0x50, 0x4E, 0x47]).write(to: tmpImg2)
        defer { try? FileManager.default.removeItem(at: tmpImg2) }
        let tmpDoc = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("quarterly-notes.txt")
        try? Data("hello".utf8).write(to: tmpDoc)
        defer { try? FileManager.default.removeItem(at: tmpDoc) }
        let tmpDir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-draft-dir-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: tmpDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }
        let elEditor = ChatTextView()
        elEditor.insertElement(elRef)
        elEditor.insertAttachmentURL(tmpImg)
        elEditor.insertAttachmentURL(tmpImg2)
        elEditor.insertAttachmentURL(tmpDoc)
        elEditor.insertAttachmentURL(tmpDir)
        elEditor.insertText("make it wider", replacementRange: elEditor.selectedRange())
        precondition(elEditor.inlineImageLabels == ["Image 1", "Image 2"], "Inline images must render as sequential text-height Image N chips")
        let imgCell = InlineImageAttachment(path: tmpImg.path, index: 1).attachmentCell as! InlinePillAttachmentCell
        let quoteCell = QuoteAttachment(quotedText: "Sample").attachmentCell as! InlinePillAttachmentCell
        precondition(imgCell.cellSize().height == quoteCell.cellSize().height && imgCell.cellSize().height == 20, "Inline image chip must match text-height quote chip (20px)")
        let fileCell = InlineFileAttachment(path: tmpDoc.path, isFolder: false).attachmentCell as! InlinePillAttachmentCell
        precondition(fileCell.displayText == "quarterly-notes.txt" && !fileCell.displayText.hasPrefix("File ·"), "Non-image inline file chip must display original filename directly")
        let elEncoded = elEditor.encodedText
        let elRoundTrip = ChatTextView()
        elRoundTrip.setEncodedText(elEncoded)
        precondition(elRoundTrip.encodedText == elEncoded && elRoundTrip.inlineImageLabels == ["Image 1", "Image 2"], "Inline element, image, file, and folder chips must round-trip in ChatTextView with sequential numbering")
        let extracted = Composer.extractInlineAttachments(elEncoded)
        precondition(extracted.text.contains("> [Workspace element: `#save-btn` (button)] \"Save Draft\"") && extracted.text.contains("make it wider"), "Inline element chip must format cleanly into message")
        precondition(extracted.files.contains(tmpImg) && extracted.files.contains(tmpImg2) && extracted.files.contains(tmpDoc), "Inline image/file/element chips must extract local URLs for upload")
        precondition(extracted.folder == tmpDir.path, "Inline folder chip must extract folder path")
        // Inline chips persist across Home <-> Session switches inside s.input / uiDrafts.
        ds.open(task: 1325)
        ds.input = elEncoded
        ds.openHive()
        precondition(ds.input != elEncoded)
        ds.open(task: 1325)
        precondition(ds.input == elEncoded, "Inline image/file/folder chips inside a session draft must survive navigating to Home and back")
        // QuickBar fn+Shift chord must NEVER trigger on synthetic .function flags (e.g. Shift+Arrow) when physical fn wasn't held.
        let fakeShiftArrow = QuickBar.shouldTriggerFnShift(keyCode: 56, flags: [.function, .shift], fnKeyHeld: false)
        precondition(!fakeShiftArrow.chordActive && !fakeShiftArrow.nextFnHeld, "Shift with synthetic .function flag must never pop QuickBar open")
        let realFnDown = QuickBar.shouldTriggerFnShift(keyCode: 63, flags: [.function], fnKeyHeld: false)
        precondition(realFnDown.nextFnHeld && !realFnDown.chordActive, "Physical fn down must track fnKeyHeld")
        let realFnShift = QuickBar.shouldTriggerFnShift(keyCode: 56, flags: [.function, .shift], fnKeyHeld: realFnDown.nextFnHeld)
        precondition(realFnShift.chordActive && realFnShift.nextFnHeld, "Physical fn + Shift must trigger QuickBar chord")
        // Offline Workspace state queue: deep-merges nested patches and persists in UserDefaults across restarts.
        ds.queuePendingViewState(taskId: 1326, patch: ["answers": ["3982": "Draft A"]])
        ds.queuePendingViewState(taskId: 1326, patch: ["answers": ["3997": "Draft B"], "tab": "all"])
        let reloadedStore = IdeStore(defaults: draftDefaults, startPolling: false)
        let pending1326 = reloadedStore.pendingViewState["1326"]
        let ans1326 = pending1326?["answers"] as? [String: String]
        precondition(ans1326?["3982"] == "Draft A" && ans1326?["3997"] == "Draft B" && (pending1326?["tab"] as? String) == "all", "Offline Workspace state patches must deep-merge and survive restart in UserDefaults")
        // Mac wake-word parser: matches whole word "hive" (with or without trailing question), rejects substrings.
        let wakeOnly = MacWakeWordListener.parseWakeTranscript("Hey Hive")
        precondition(wakeOnly?.triggered == true && wakeOnly?.command == "", "Standalone 'Hey Hive' must trigger Quick Bar voice mode")
        let wakeCmd = MacWakeWordListener.parseWakeTranscript("Hive, what time is it in Tokyo?")
        precondition(wakeCmd?.triggered == true && wakeCmd?.command == "what time is it in Tokyo", "Wake word + question must extract the spoken question")
        precondition(MacWakeWordListener.parseWakeTranscript("archive this beehive please") == nil, "Substrings like archive/beehive must never false-trigger wake word")
        // QuickBar widget guard: never show a blank widget box unless hasCustomView is true.
        precondition(!QuickBar.shouldShowWidget(sessionId: 1325, viewRev: 3, hasCustomView: false), "QuickBar must never render a blank widget when hasCustomView is false")
        precondition(QuickBar.shouldShowWidget(sessionId: 1325, viewRev: 3, hasCustomView: true), "QuickBar must render widget when sessionId, viewRev, and hasCustomView are valid")
        // QuickBar stale-session guard: fresh opens clear old completed sessions; only in-flight or freshly-arrived (<120s) unseen answers stay.
        let nowRef = Date()
        precondition(QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nil, now: nowRef), "Completed previously-seen QuickBar session must clear on next open")
        precondition(QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nowRef.addingTimeInterval(-300), now: nowRef), "Stale unseen reply older than 2 min must clear on next open")
        precondition(!QuickBar.shouldClearStaleReplyOnOpen(sending: false, unseenFinishedAt: nowRef.addingTimeInterval(-20), now: nowRef), "Fresh unseen reply that finished while hidden should surface once")
        precondition(!QuickBar.shouldClearStaleReplyOnOpen(sending: true, unseenFinishedAt: nil, now: nowRef), "In-flight QuickBar request must stay visible")
        // ReplyTextView horizontal wrap guard: probing wider width must never leave textContainer wider than bounds.width.
        let wrapReplyView = ReplyTextView(frame: NSRect(x: 0, y: 0, width: 420, height: 120))
        wrapReplyView.wraps = true
        wrapReplyView.textStorage?.setAttributedString(Prose.attributed("This is a long line of text that must wrap cleanly inside 420 points without clipping mid-word on the right edge.", code: false))
        wrapReplyView.setFrameSize(NSSize(width: 420, height: 120))
        wrapReplyView.textContainer?.containerSize = NSSize(width: 760, height: CGFloat.greatestFiniteMagnitude)
        wrapReplyView.layout()
        precondition(abs((wrapReplyView.textContainer?.containerSize.width ?? 0) - 420) < 1.0, "ReplyTextView layout must lock wrap width to bounds.width")
        // ChatTextView dark-mode foregroundColor guard: text typed next to @Quote/Image/File chips must NEVER lose light color.
        let darkEd = ChatTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 74))
        darkEd.insertQuote("5. Core Apps & Add-ons: Built-in vs. Add-on, and what Add-on categories actually exist?")
        darkEd.insertText("Not try to group things into categories", replacementRange: darkEd.selectedRange())
        let typingColor = (darkEd.typingAttributes[.foregroundColor] as? NSColor)?.usingColorSpace(.sRGB)
        precondition(typingColor != nil && (typingColor!.redComponent * 0.299 + typingColor!.greenComponent * 0.587 + typingColor!.blueComponent * 0.114) > 0.7, "typingAttributes after inline chip must stay bright light text")
        var foundDarkRun = false
        if let ts = darkEd.textStorage {
            ts.enumerateAttributes(in: NSRange(location: 0, length: ts.length), options: []) { attrs, _, _ in
                if attrs[.attachment] != nil { return }
                let col = (attrs[.foregroundColor] as? NSColor)?.usingColorSpace(.sRGB)
                if col == nil || (col!.redComponent * 0.299 + col!.greenComponent * 0.587 + col!.blueComponent * 0.114) < 0.7 { foundDarkRun = true }
            }
        }
        precondition(!foundDarkRun, "ChatTextView must never contain dark or uncolored text runs on dark background")
        // Middle-ellipsis quote formatting shows both start and end, and insertQuote stays inline without forcing a newline.
        let mid = QuotePreviewFormat.middleEllipsis("5. Core Apps & Add-ons: Built-in vs. Add-on, and what Add-on categories actually exist?")
        precondition(mid.hasPrefix("5. Core Apps") && mid.contains(" … ") && mid.hasSuffix("actually exist?"), "Quote preview must use middle ellipsis showing start and end: \(mid)")
        darkEd.insertQuote("Second quoted block")
        precondition(darkEd.encodedText.contains("\(ChatTextView.quoteStart)Second quoted block\(ChatTextView.quoteEnd)") && !darkEd.encodedText.contains("\n\(ChatTextView.quoteStart)Second quoted block"), "Inserting a quote into non-empty composer must stay inline without forcing a newline")
        // Copy & paste of inline quote/image chips preserves chip properties inside Hive and exports clean plain text for external apps.
        darkEd.setSelectedRange(NSRange(location: 0, length: darkEd.textStorage?.length ?? 0))
        let chipPb = NSPasteboard.withUniqueName()
        precondition(darkEd.copySelectionToPasteboard(chipPb), "Copying composer chips must populate pasteboard")
        precondition(chipPb.string(forType: ChatTextView.hiveChipPasteboardType)?.contains("\(ChatTextView.quoteStart)Second quoted block\(ChatTextView.quoteEnd)") == true, "Hive pasteboard type must retain encoded chips")
        precondition(chipPb.string(forType: .string)?.contains("> Second quoted block") == true, "Plain-text fallback must export readable quote text for external apps")
        let pastedEd = ChatTextView(frame: NSRect(x: 0, y: 0, width: 500, height: 74))
        precondition(pastedEd.pasteEncodedFromPasteboard(chipPb), "Pasting Hive chip payload must reconstruct attachments")
        precondition(pastedEd.encodedText.contains("\(ChatTextView.quoteStart)Second quoted block\(ChatTextView.quoteEnd)"), "Reconstructed paste must preserve quote chip intact")
        let gateTask = TaskItem(id: 1337, title: "Fix YouTube", status: "needs", project: "", need: "inspect above", updated: 0, why: "3 completion checks failed (\"missing workspace\")", needsIsError: true), quotaTask = TaskItem(id: 1338, title: "Quota hit", status: "needs", project: "", need: "Switch model", updated: 0, why: "429 quota exceeded", needsIsError: true)
        precondition(!gateTask.isProviderError && quotaTask.isProviderError, "Provider-error discriminator must separate completion gates from model errors")
        let directRestart = ApprovalItem(id: "a1", taskId: 1, tool: "mac_shell", action: "restart_hive", summary: "Restart Hive", targetApp: "", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: true), directShell = ApprovalItem(id: "a2", taskId: 1, tool: "mac_shell", action: "destructive_shell", summary: "Delete folder", targetApp: "", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: false), outboundApr = ApprovalItem(id: "a3", taskId: 1, tool: "publish_approval", action: "publish_action", summary: "Send email", targetApp: "Safari", targetUrl: "https://portal.example.edu", status: "pending", taskTitle: "", detail: "To: Dr. Smith\nBody: Hi"), pubAddon = ApprovalItem(id: "a4", taskId: 1, tool: "ui", action: "publish_addon", summary: "Publish Demo App", targetApp: "Hive Marketplace", targetUrl: "", status: "pending", taskTitle: "", detail: nil, directExec: true, directExecSilent: false)
        precondition(directRestart.primaryActionLabel(hasEdits: false) == "Restart & Install Now" && directRestart.primaryConsequence(hasEdits: false).contains("install script immediately") && directShell.primaryActionLabel(hasEdits: false) == "Run now" && directShell.primaryConsequence(hasEdits: false).contains("exact script immediately") && outboundApr.primaryActionLabel(hasEdits: false) == "Approve & send" && outboundApr.primaryActionLabel(hasEdits: true) == "Send edited" && pubAddon.primaryActionLabel(hasEdits: false) == "Publish now" && !pubAddon.canAlwaysAllow)
        let r1 = ChatEntry(id: 11, who: "agent", text: "still reading this"), r2 = ChatEntry(id: 13, who: "agent", text: "new reply"), wLog = [ChatEntry(id: 10, who: "owner", text: "q1"), r1, ChatEntry(id: 12, who: "owner", text: "q2"), r2]
        let keepPinned = IdeStore.splitWorkspaceReplies(log: wLog, replies: [r2, r1], checkedLogId: 0, pinnedIds: [11]), keepUnread = IdeStore.splitWorkspaceReplies(log: wLog, replies: [r2, r1], checkedLogId: 5, pinnedIds: []), afterCatchup = IdeStore.splitWorkspaceReplies(log: wLog, replies: [r2, r1], checkedLogId: 11, pinnedIds: [])
        precondition(keepPinned.visible.map(\.id) == [11, 13] && keepPinned.earlier.isEmpty && keepUnread.visible.map(\.id) == [11, 13] && afterCatchup.visible.map(\.id) == [13] && afterCatchup.earlier.map(\.id) == [11], "Workspace reading preservation must keep pinned/unread replies and collapse caught-up replies")
        let pTasks = [TaskItem(id: 1, title: "Read done", status: "done", project: "", need: "", updated: 500, reviewedAt: 500), TaskItem(id: 2, title: "Working", status: "working", project: "", need: "", updated: 600, reviewedAt: 0), TaskItem(id: 3, title: "Unread done", status: "done", project: "", need: "", updated: 400, reviewedAt: 0), TaskItem(id: 4, title: "Unread waiting", status: "needs", project: "", need: "Approve", updated: 300, reviewedAt: 0), TaskItem(id: 5, title: "Re-updated done", status: "done", project: "", need: "", updated: 700, reviewedAt: 650)]
        precondition(IdeStore.sortPanelTasks(pTasks).map(\.id) == [5, 2, 1, 3, 4] && IdeStore.shouldAutoMarkReadOnLeave(pTasks[2], keptUnread: []) && !IdeStore.shouldAutoMarkReadOnLeave(pTasks[2], keptUnread: [3]) && !IdeStore.shouldAutoMarkReadOnLeave(pTasks[0], keptUnread: []) && !IdeStore.shouldAutoMarkReadOnLeave(pTasks[1], keptUnread: []))
        let mdDoc = "# Summary\n\nParagraph one.\n\n| A | B |\n|---|---|\n| Cell1 | Cell2 |\n\nParagraph two.", attrDoc = UnifiedMarkdownBuilder.build(mdDoc)
        precondition(RichOutcomeParser.parse(mdDoc).count == 1 && attrDoc.string.contains("Summary") && attrDoc.string.contains("Paragraph one.") && attrDoc.string.contains("Cell1") && attrDoc.string.contains("Paragraph two."))
        precondition(IdeStore.resolveLocalPath("/opt/hive", slug: "hive", home: "/Users/you", exists: { $0 == "/Users/you/hive" }) == "/Users/you/hive" && IdeStore.displayFolderPath("/opt/hive", slug: "hive", home: "/Users/you", exists: { $0 == "/Users/you/hive" }) == "~/hive")
        let diffBlocks = RichOutcomeParser.parse("```diff\ndiff --git a/foo.swift b/foo.swift\n--- a/foo.swift\n+++ b/foo.swift\n@@ -1 +1 @@\n-old\n+new\n```"), diffSecs = DiffParser.split("diff --git a/foo.swift b/foo.swift\n--- a/foo.swift\n+++ b/foo.swift\n@@ -1 +1 @@\n-old\n+new\n")
        precondition(diffBlocks.contains(where: { if case .diff = $0 { return true }; return false }) && diffSecs.count == 1 && diffSecs[0].path == "foo.swift" && diffSecs[0].added == 1 && diffSecs[0].removed == 1)
        let detBlocks = RichOutcomeParser.parse("Lead summary.\n\n<details><summary>Details: Summary table &amp; &quot;quoted&quot; &#39;risk&#39; &lt;tier&gt;</summary>\n- Item A\n- Item B\n</details>")
        precondition(detBlocks == [.document("Lead summary."), .collapsible("Details: Summary table & \"quoted\" 'risk' <tier>", "- Item A\n- Item B")], "RichOutcomeParser must parse <details><summary> and decode HTML entities cleanly without raw tags or &amp;: \(detBlocks)")
        precondition(Composer.shouldCollapseDecisionOverCanvas(dashboard: true, sessionHasView: true, activeOutcomeTaskId: nil) && !Composer.shouldCollapseDecisionOverCanvas(dashboard: true, sessionHasView: true, activeOutcomeTaskId: 42) && !Composer.shouldCollapseDecisionOverCanvas(dashboard: true, sessionHasView: false, activeOutcomeTaskId: nil), "Decision card must collapse over live HTML Workspace canvas and stay expanded on Task Outcomes")
        precondition(Composer.rendersDecisionInline(dashboard: true, sessionHasView: true, activeOutcomeTaskId: 42) && Composer.rendersDecisionInline(dashboard: true, sessionHasView: false, activeOutcomeTaskId: 42) && Composer.rendersDecisionInline(dashboard: true, sessionHasView: false, activeOutcomeTaskId: nil) && !Composer.rendersDecisionInline(dashboard: true, sessionHasView: true, activeOutcomeTaskId: nil) && !Composer.rendersDecisionInline(dashboard: false, sessionHasView: false, activeOutcomeTaskId: 42) && !Composer.rendersDecisionInline(dashboard: true, sessionHasView: false, activeOutcomeTaskId: 42, inFolder: true), "Decision card must render inline inside scrollable Task Outcomes and non-canvas Workspace (never pinned above Composer clipping content), while staying collapsed over live HTML canvas")
        let plainNeedDec = TaskItem(id: 28571, title: "Review grant drafts", status: "needs", project: "demo", need: "Confirm the drafted answers above", updated: 500, why: "Awaiting owner review", outcome: String(repeating: "Draft paragraph with full text. ", count: 30), workspaceDecision: true)
        let plainWait = TaskOutcomeWorkspaceView.waitingDisplay(item: plainNeedDec, detail: nil)
        precondition(plainWait.hasClarifyCard && plainWait.showNeed.isEmpty && plainWait.bodyText.contains("Draft paragraph with full text."), "Inline workspaceDecision without options must still suppress duplicate Waiting on while keeping full outcome visible")
        let merged = ChatEntry.mergeLocalAndServerLogs(
            local: [["id": 1, "who": "owner", "text": "Expand catalog"], ["id": 2, "who": "agent", "text": "Option 1 or Option 2?"]],
            server: [["id": 100, "who": "owner", "text": "Expand catalog"], ["id": 101, "who": "owner", "text": "Clarification selected: Option 2\nAdditional owner note: no latin"], ["id": 102, "who": "hive", "text": "Couldn't wake Antigravity: run agy login"]]
        )
        precondition(merged.count == 4 && (merged[2]["text"] as? String)?.contains("Clarification selected: Option 2") == true && (merged[3]["who"] as? String) == "hive" && (merged[2]["id"] as? Int) == 1_000_000_101, "mergeLocalAndServerLogs must surface Hive clarify/owner/hive rows alongside local transcripts without duplicating local turns or colliding IDs")
        // recursive bold+link + file:/// & hive:/// links, bulleted/local image resolution, and Dock reopen even when floating NSPanels exist:
        let nestedMd = "- **[index.html](hive:///Users/you/previews/index.html)** — **Option 1 (`A`)** and [notes](file:///Users/you/notes.md)"
        let nestedAttr = UnifiedMarkdownBuilder.build(nestedMd)
        precondition(!nestedAttr.string.contains("hive:///") && !nestedAttr.string.contains("file:///") && !nestedAttr.string.contains("`A`") && nestedAttr.string.contains("index.html") && nestedAttr.string.contains("Option 1 (A)"), "UnifiedMarkdownBuilder must recursively parse links and inline code inside **bold**: \(nestedAttr.string)")
        var foundLinkUrls: [String] = []
        nestedAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: nestedAttr.length)) { val, _, _ in
            if let u = val as? URL { foundLinkUrls.append(u.absoluteString) }
        }
        precondition(foundLinkUrls.contains("hive:///Users/you/previews/index.html") && foundLinkUrls.contains("file:///Users/you/notes.md"), "Nested bold links and file:// links must retain clickable NSAttributedString .link attributes: \(foundLinkUrls)")
        precondition(IdeStore.localFileURL(for: "hive:///Users/you/a%20b/index.html")?.path == "/Users/you/a b/index.html" && IdeStore.localFileURL(for: "file:///Users/you/notes.md")?.path == "/Users/you/notes.md" && IdeStore.localFileURL(for: "hive://file?path=%2FUsers%2Fyou%2Fmy%20shot%20%281%29.png")?.path == "/Users/you/my shot (1).png" && IdeStore.localFileURL(for: "hive://file?tab=1&path=%2FUsers%2Fyou%2Fshot.png&open=1")?.path == "/Users/you/shot.png" && IdeStore.localFileURL(for: "hive://file?other=1") == nil && IdeStore.localFileURL(for: "/api/files/77") == nil && IdeStore.localFileURL(for: "hive://task/42") == nil, "localFileURL must resolve hive://file?path=, hive:///, and file:// local paths without touching /api/* or hive://task/ routes")
        let outcomeImgMd = "Captured:\n- [`shot-1.png`](hive://file?path=%2FUsers%2Fyou%2Fshot-1.png) — before\n- [`shot-2.png`](/api/files/9002) — after\n- [notes.md](hive://file?path=%2FUsers%2Fyou%2Fnotes.md)\n- [report.pdf](/api/files/9003)\n- [Rules](hive://knowledge?tab=rules)\n```md\n[ignored.png](/api/files/9999)\n```"
        let outcomeBlocks = RichOutcomeParser.parse(outcomeImgMd), imgSrcHive = OutcomeImageSource.resolve("hive://file?path=%2FUsers%2Fyou%2Fshot-1.png"), imgSrcApi = OutcomeImageSource.resolve("/api/files/9002")
        precondition(imgSrcHive.localURL?.path == "/Users/you/shot-1.png" && imgSrcApi.apiPath == "/api/files/9002" && imgSrcApi.localURL == nil && outcomeBlocks.count == 2 && outcomeBlocks[1] == .imageGallery([OutcomeImageItem(caption: "shot-1.png", source: "hive://file?path=%2FUsers%2Fyou%2Fshot-1.png"), OutcomeImageItem(caption: "shot-2.png", source: "/api/files/9002")]), "RichOutcomeParser must extract image links into .imageGallery while skipping non-images and code fences: \(outcomeBlocks)")
        precondition(IdeStore.serverFileURL(for: "/api/files/home-prototype-1.html", base: "https://hive-edge.example.workers.dev/", token: "tok123")?.absoluteString == "https://hive-edge.example.workers.dev/api/files/home-prototype-1.html?key=tok123" && IdeStore.serverFileURL(for: "/api/files/10185-Screenshot 05.51.png", base: "https://hive-edge.example.workers.dev/", token: "tok123")?.absoluteString == "https://hive-edge.example.workers.dev/api/files/10185-Screenshot%2005.51.png?key=tok123" && IdeStore.serverFileURL(for: "/Users/you/local.html", base: "https://hive-edge.example.workers.dev", token: "tok123") == nil, "serverFileURL must authenticate and percent-encode /api/* and /app/* links without capturing local paths")
        let emptyAltGallery = RichOutcomeParser.extractImageLinks(from: "Proof: ![](/api/files/9005)")
        precondition(emptyAltGallery == [OutcomeImageItem(caption: "9005", source: "/api/files/9005")], "extractImageLinks must support empty-alt inline images: \(emptyAltGallery)")
        let fuTok = ChatTextView.followUpToken(id: 2303, title: "Home prototypes")
        precondition(Composer.extractFollowUpIds("\(fuTok) check option 2") == [2303] && Composer.formatInlineMessage("\(fuTok) check option 2") == "> Follow up on “Home prototypes”\n\ncheck option 2", "Inline Follow-up chip must encode, extract task ID, and format markdown cleanly")
        let bulletImgBlocks = RichOutcomeParser.parse("- ![Shot](/api/files/Users/you/shot.png)")
        precondition(bulletImgBlocks == [.image("Shot", "/api/files/Users/you/shot.png")], "RichOutcomeParser must parse bullet-prefixed markdown images")
        let srcMistaken = AttachmentPreview.resolvedSource(for: "/api/files/Users/you/shot.png")
        let srcFile = AttachmentPreview.resolvedSource(for: "file:///Users/you/a%20b.png")
        let srcEdge = AttachmentPreview.resolvedSource(for: "https://hive-edge.example.workers.dev/api/files/8540")
        precondition(srcMistaken.localPath == "/Users/you/shot.png" && srcMistaken.apiPath == "/api/files/Users/you/shot.png" && srcFile.localPath == "/Users/you/a b.png" && srcEdge.apiPath == "/api/files/8540", "AttachmentPreview.resolvedSource must recover mistaken /api/files/Users/... paths, file:// URIs, and full Edge /api/files URLs")
        precondition(AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: []) && AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: false, miniaturized: false)]) && AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: true, miniaturized: true)]) && !AppDelegate.shouldReopenMainWindow(hasVisibleWindowsFlag: true, mainWindows: [(visible: true, miniaturized: false)]), "Dock reopen must restore main Hive window even when macOS passes hasVisibleWindows=true due to floating HUD panels")
        var queued = [1, 2, 3].map { PendingAttachmentItem(id: $0, url: URL(fileURLWithPath: "/tmp/\($0).png")) }; var lastId = 0, inserted: [String] = []
        for pa in queued where pa.id > lastId { lastId = max(lastId, pa.id); inserted.append(pa.url.lastPathComponent) }
        queued.removeAll { $0.id <= lastId }; precondition(inserted == ["1.png", "2.png", "3.png"] && queued.isEmpty)
        precondition(AppsPage.appIcon(for: "custom-app") == "macwindow" && safeJSONData(42) == nil && safeJSONData(NSNull()) == nil && safeJSONString(["bad": Double.nan, "ok": true])?.contains("\"ok\":true") == true)
        let numArgsEntries = IdeStore.entries([["id": 77, "who": "tool-item", "text": #"{"tool":"task_status","arguments":{"task":1570,"done":true,"limit":20,"empty":null,"tags":["a","b"]},"output":"ok"}"#]], inTask: true)
        precondition(numArgsEntries.count == 1 && numArgsEntries[0].stepInput.contains("done: true") && numArgsEntries[0].stepInput.contains("task: 1570") && !numArgsEntries[0].stepInput.contains("empty:"))
        precondition(IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: false, newerSourceAvailable: false) == .upToDate && IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: false, newerSourceAvailable: true) == .available && IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: false) == .readyToRestart && IdeStore.macUpdatePhase(staleOnDisk: false, stagedPending: true, newerSourceAvailable: true) == .available && IdeStore.macUpdatePhase(staleOnDisk: true, stagedPending: false, newerSourceAvailable: false) == .readyToRestart && !IdeStore.shouldOfferRunLocally(nodeServer: "https://hive-edge.example.workers.dev") && IdeStore.shouldOfferRunLocally(nodeServer: "") && IdeStore.shouldOfferRunLocally(nodeServer: "http://127.0.0.1:8790") && IdeStore.savedVmBackupServer(nodeServer: "http://127.0.0.1:8790", backupServer: "https://hive-edge.example.workers.dev") == "https://hive-edge.example.workers.dev" && IdeStore.savedVmBackupServer(nodeServer: "https://hive-edge.example.workers.dev", backupServer: "https://hive-edge.example.workers.dev") == nil)
        let longQCell = QuoteAttachment(quotedText: "Prep ASM Operating Grant (Tue, Dec 22, 4:15p–4:55p)").attachmentCell as! InlinePillAttachmentCell
        precondition(longQCell.cellSize().width <= 230, "Quote chip must stay trimmer (<=230px) to flow inline: \(longQCell.cellSize().width)")
        // + instant click-in sidebar read:
        precondition(TaskItem(id: 1, title: "D", status: "done", project: "", need: "", updated: 1).canRetire && TaskItem(id: 2, title: "I", status: "idle", project: "", need: "", updated: 1).canRetire && TaskItem(id: 3, title: "W", status: "waiting_on", project: "", need: "", updated: 1).canRetire && !TaskItem(id: 4, title: "X", status: "dropped", project: "", need: "", updated: 1).canRetire)
        let agyExt = TaskItem(id: 1817, title: "Agy", status: "working", project: "", need: "", updated: 1, mode: "external", agentRole: "external", agentKind: "claude", agentName: "antigravity:conv-1", provider: "", agentModel: "", agentEffort: ""), codexExt = TaskItem(id: 1818, title: "Codex", status: "working", project: "", need: "", updated: 1, mode: "external", agentRole: "external", agentKind: "claude", agentName: "codex:t1", provider: "")
        var agyXH = agyExt; agyXH.agentEffort = "xhigh"
        precondition(Composer.inferredProvider(for: agyExt) == "antigravity" && Composer.inferredProvider(for: codexExt) == "codex" && Composer.shownEffort(for: agyExt, editingTask: true, defaultEffort: "medium", activeEffort: "medium") == "" && Composer.shownModel(for: agyExt, editingTask: true, defaultModel: "gpt-5", activeModel: "gpt-5") == "" && Composer.shownEffort(for: agyXH, editingTask: true, defaultEffort: "medium", activeEffort: "medium") == "xhigh" && Composer.effortLabel("xhigh") == "Extra high")
        let preT = TaskItem(id: 18191, title: "Build API", status: "working", project: "", need: "", updated: 10), waitT = TaskItem(id: 18192, title: "Deploy UI", status: "waiting_on", project: "", need: "", updated: 11, why: "After API", needsIsError: true, dependsOn: [18191])
        precondition(IdeStore.pending.contains("waiting_on") && IdeStore.active.contains("waiting_on") && waitT.statusLabel == "Up next" && !waitT.effectiveNeedsIsError && !IdeStore.isPanelTaskUnread(waitT) && TaskOutcomeWorkspaceView.sidebarIconName(for: waitT) == "clock" && TaskOutcomeWorkspaceView.upNextSummary(for: waitT, unmetDeps: [preT]) == "Up next — after Build API")
        let cOpt = ClarifyOption(index: 0, label: "Dark", detail: "", recommended: true), needsF = TaskItem(id: 18201, title: "F", status: "needs", project: "", need: "Theme?", updated: 20, workspaceDecision: true, clarifyOptions: [cOpt], clarifyTaskId: 18201), doneS = TaskItem(id: 18202, title: "O", status: "done", project: "", need: "", updated: 21), staleC = TaskItem(id: 18203, title: "S", status: "needs", project: "", need: "Old?", updated: 22, workspaceDecision: true, clarifyOptions: [cOpt], clarifyTaskId: 18202)
        precondition(Composer.activeDecision(dashboard: true, sessionTask: needsF, selectedOutcomeTask: doneS, allTasks: [needsF, doneS], answeredKey: nil) == nil && Composer.activeDecision(dashboard: true, sessionTask: staleC, selectedOutcomeTask: nil, allTasks: [staleC, doneS], answeredKey: nil) == nil && Composer.activeDecision(dashboard: true, sessionTask: needsF, selectedOutcomeTask: nil, allTasks: [needsF], answeredKey: nil)?.id == 18201 && Composer.activeDecision(dashboard: true, sessionTask: needsF, selectedOutcomeTask: nil, allTasks: [needsF], answeredKey: Composer.clarifyKey(for: needsF)) == nil)
        let rStore = IdeStore(defaults: defaults, startPolling: false); rStore.now = 5000; rStore.tasks = [TaskItem(id: 501, title: "Item", status: "done", project: "", need: "", updated: 4000, mode: "checklist", reviewedAt: 0, unreadUpdates: 2)]
        rStore.rememberOpenedTask(501, forSession: "a1"); var stPoll = [TaskItem(id: 501, title: "Item", status: "done", project: "", need: "", updated: 4000, mode: "checklist", reviewedAt: 0, unreadUpdates: 2)]; rStore.applyOptimisticReadState(to: &stPoll, nowMs: 5500)
        precondition(!IdeStore.isPanelTaskUnread(rStore.tasks[0]) && rStore.tasks[0].unreadUpdates == 0 && !IdeStore.isPanelTaskUnread(stPoll[0]) && stPoll[0].unreadUpdates == 0)
        rStore.recordOptimisticUnread(501, nowMs: 5600); var stRead = [TaskItem(id: 501, title: "Item", status: "done", project: "", need: "", updated: 4000, mode: "checklist", reviewedAt: 5000)]; rStore.applyOptimisticReadState(to: &stRead, nowMs: 5700)
        precondition(IdeStore.isPanelTaskUnread(rStore.tasks[0]) && IdeStore.isPanelTaskUnread(stRead[0]))
        // Skewed client wall clock (+60s ahead of server) must keep stale polls read while immediately surfacing a genuine newer server update.
        rStore.now = 5000; rStore.tasks = [TaskItem(id: 502, title: "Skewed clock task", status: "done", project: "", need: "", updated: 4000, mode: "checklist", reviewedAt: 0)]
        rStore.markPanelTaskReadImmediately(502, persist: false, nowMs: 65_000)
        var stalePolled = [TaskItem(id: 502, title: "Skewed clock task", status: "done", project: "", need: "", updated: 4000, mode: "checklist", reviewedAt: 0)]
        rStore.applyOptimisticReadState(to: &stalePolled, nowMs: 66_000)
        precondition(!IdeStore.isPanelTaskUnread(stalePolled[0]), "Stale poll must stay read within optimistic window")
        var freshUpdate = [TaskItem(id: 502, title: "Skewed clock task", status: "done", project: "", need: "", updated: 5050, mode: "checklist", reviewedAt: 0)]
        rStore.applyOptimisticReadState(to: &freshUpdate, nowMs: 67_000)
        precondition(IdeStore.isPanelTaskUnread(freshUpdate[0]), "Genuine newer server update must immediately mark unread even when client wall clock is +60s skewed")
        // Consolidated Home grouping: ONE unified Agents list sorted strictly by most recently updated activity descending, never hiding sessions with unread checklist tasks in Digest -> Finished/Paused.
        let extIdle = TaskItem(id: 2101, title: "Verify turn", status: "idle", project: "demo", need: "", updated: 6000, sessionTitle: "External Session", progress: "Finished turn and verified tests", mode: "external", agentRole: "external", agentName: "antigravity:conv-idle", reviewedAt: 0)
        let extOpen = TaskItem(id: 2102, title: "Open task", status: "open", project: "demo", need: "", updated: 5900, sessionTitle: "Open Session", progress: "Awaiting follow-up", reviewedAt: 0)
        let extWait = TaskItem(id: 2103, title: "Queued step", status: "waiting_on", project: "demo", need: "", updated: 5800, sessionTitle: "Up Next Session", progress: "Waiting on prerequisite", reviewedAt: 0)
        let schedTask = TaskItem(id: 2104, title: "Nightly check", status: "queued", project: "demo", need: "", updated: 5700, progress: "[scheduled] Runs at 9:00 AM", reviewedAt: 0)
        let schedIdle = TaskItem(id: 2105, title: "Daily digest", status: "idle", project: "demo", need: "", updated: 5600, progress: "[scheduled] Daily digest", reviewedAt: 0)
        let pinnedIdle = TaskItem(id: 2106, title: "Pinned helper", status: "idle", project: "demo", need: "", updated: 5500, reviewedAt: 0, pinned: true)
        let doneUnrev = TaskItem(id: 2107, title: "Done build", status: "done", project: "demo", need: "", updated: 5400, outcome: "Build passed", reviewedAt: 0)
        let doneRev = TaskItem(id: 2108, title: "Old build", status: "done", project: "demo", need: "", updated: 5300, outcome: "Archived", reviewedAt: 5300)
        let needsItem = TaskItem(id: 2109, title: "Clarify deploy", status: "needs", project: "demo", need: "Pick target", updated: 5200, reviewedAt: 0)
        let workingItem = TaskItem(id: 2110, title: "Running suite", status: "working", project: "demo", need: "", updated: 5100, progress: "Running tests", reviewedAt: 0)
        // Regression: done session whose focus task IS reviewed (reviewedAt == updated), but has 2 older unread done checklist tasks.
        let focusRev = TaskItem(id: 2111, title: "Checklist session", status: "done", project: "demo", need: "", updated: 5350, outcome: "All steps finished", mode: "direct", agentId: 77, reviewedAt: 5350)
        let olderUnread1 = TaskItem(id: 2112, title: "Older step 1", status: "done", project: "demo", need: "", updated: 5320, outcome: "Step 1 done", mode: "checklist", agentId: 77, reviewedAt: 0)
        let olderUnread2 = TaskItem(id: 2113, title: "Older step 2", status: "done", project: "demo", need: "", updated: 5310, outcome: "Step 2 done", mode: "checklist", agentId: 77, reviewedAt: 0)
        let homeStore = IdeStore(defaults: defaults, startPolling: false)
        homeStore.tasks = [extIdle, extOpen, extWait, schedTask, schedIdle, pinnedIdle, doneUnrev, doneRev, needsItem, workingItem, focusRev, olderUnread1, olderUnread2]
        let g1 = AgentsPage.homeGroups(homeStore.sessions)
        precondition(g1.agents.map(\.focus.id) == [2101, 2102, 2103, 2106, 2107, 2111, 2108, 2109, 2110], "Unified Agents must sort strictly by recency descending and keep read (0 unread) sessions visible: \(g1.agents.map(\.focus.id))")
        let hiddenCheckSess = g1.agents.first { $0.focus.id == 2111 }
        precondition(hiddenCheckSess != nil && hiddenCheckSess!.unreadCount == 2 && hiddenCheckSess!.hasUnread, "Reviewed focus session with 2 older unread checklist tasks must stay in Agents with unreadCount == 2")
        precondition(g1.scheduled.map(\.focus.id) == [2104, 2105], "Only scheduled sessions belong in Digest -> Scheduled")
        let rowContent = AgentsPage.homeRowContent(for: extIdle)
        precondition(rowContent.heading == "External Session" && rowContent.detail == "Finished turn and verified tests", "Idle row must show sessionTitle and latest progress summary")
        // Marking sessions read (0 unread) keeps them visible in recency order on Home instead of making them disappear.
        homeStore.open(task: extIdle.id)
        homeStore.tasks[0].reviewedAt = 6000
        homeStore.tasks[5].reviewedAt = 5500
        let g2 = AgentsPage.homeGroups(homeStore.sessions)
        precondition(g2.agents.contains { $0.focus.id == 2101 } && g2.agents.contains { $0.focus.id == 2106 } && g2.agents.contains { $0.focus.id == 2108 }, "Read (0 unread) sessions must remain visible in recency-ordered Agents")
        homeStore.tasks[0].updated = 7000
        let g3 = AgentsPage.homeGroups(homeStore.sessions)
        precondition(g3.agents.first?.focus.id == 2101, "New turn activity must lift session to the top of Agents")
        let agyWakeErr = TaskItem(id: 22781, title: "Wake err", status: "needs", project: "hive", need: "Click Sign in to Antigravity below", updated: 1, why: "Saved your reply in Hive, but Antigravity CLI on your Mac isn’t signed in yet", mode: "external", agentRole: "external", agentName: "antigravity:conv-1", needsIsError: true)
        let genericWakeErr = TaskItem(id: 22782, title: "Wake err 2", status: "needs", project: "hive", need: "Click Retry wake below", updated: 1, why: "Saved your reply in Hive, but Hive couldn’t wake this idle external session", mode: "external", agentRole: "external", agentName: "codex:t1", needsIsError: true)
        let normalErr = TaskItem(id: 22783, title: "Normal err", status: "needs", project: "hive", need: "Retry", updated: 1, why: "429 quota", agentRole: "worker", needsIsError: true)
        precondition(Composer.externalWakeActionKind(for: agyWakeErr, localAgySignedIn: false) == "agy_sign_in" && Composer.externalWakeActionKind(for: agyWakeErr, localAgySignedIn: true) == "agy_sign_in" && Composer.externalWakeActionKind(for: genericWakeErr, localAgySignedIn: true) == "retry_wake" && Composer.externalWakeActionKind(for: normalErr, localAgySignedIn: false) == "", "External wake error banner must surface 1-click Antigravity sign-in or Retry wake CTA")
        // Instant optimistic Home session + attachment title stripping:
        precondition(HomeComposer.optimisticTitle("[Image 1: Screenshot 2026-12-23 at 20.56.04.png]\n\nCheck the weekly slides", files: [tmpImg], project: "demo") == "Check the weekly slides")
        precondition(HomeComposer.optimisticTitle("[Image 1: a.png] [File: b.pdf] Compare both", files: [tmpImg], project: "demo") == "Compare both")
        precondition(HomeComposer.optimisticTitle("Attachment: /var/lib/hive/files/9-pic.png\n\nFix header contrast", files: [tmpImg], project: "demo") == "Fix header contrast")
        precondition(HomeComposer.optimisticTitle("[Image 1: Screenshot 2026-12-23 at 20.56.04.png]", files: [tmpImg], project: "demo") == "Image attachment")
        precondition(HomeComposer.optimisticTitle("[File: quarterly-notes.txt]", files: [tmpDoc], project: "demo") == "File attachment")
        precondition(HomeComposer.optimisticTitle("", files: [tmpImg], project: "demo") == "Image attachment")
        precondition(HomeComposer.optimisticTitle("[ImageMagick] resize bug", files: [], project: "") == "[ImageMagick] resize bug")
        let optStore = IdeStore(defaults: defaults, startPolling: false)
        optStore.tasks = [TaskItem(id: 300, title: "Older", status: "done", project: "demo", need: "", updated: 1000, reviewedAt: 1000)]
        let optId = HomeComposer.beginOptimisticSession(in: optStore, text: "[Image 1: shot.png]\n\nInspect homepage layout", files: [tmpImg], folder: "/Users/you/demo-app", project: "demo-app")
        precondition(HomeComposer.isOptimistic(optId), "Optimistic home session must use negative temp ID")
        let optActive = AgentsPage.homeGroups(HomeComposer.visibleSessions(optStore.sessions)).agents
        precondition(optActive.map(\.focus.id) == [optId, 300] && optActive[0].focus.displayTitle == "Inspect homepage layout" && optActive[0].focus.progress == "Uploading attachments…", "Home submit must surface instantly at the top of Agents with clean stripped title")
        precondition(optStore.sessionTag(for: optActive[0].focus)?.name == "demo-app", "Optimistic session must resolve folder badge immediately")
        // Stale /api/state poll overwriting optStore.tasks mid-upload must NOT erase the optimistic card.
        optStore.tasks = [TaskItem(id: 300, title: "Older", status: "done", project: "demo", need: "", updated: 1000, reviewedAt: 1000)]
        precondition(AgentsPage.homeGroups(HomeComposer.visibleSessions(optStore.sessions)).agents.map(\.focus.id) == [optId, 300], "Stale state poll must not wipe in-flight optimistic Home session")
        // Once server returns real ID, loadedTask populates immediately and visibleSessions deduplicates as soon as realId enters tasks.
        optStore.selectedChat = 301
        HomeComposer.finishOptimisticSession(in: optStore, tempId: optId, ok: true, maxIdBefore: 300)
        precondition(optStore.loadedTask?.id == 301 && optStore.loadedTask?.displayTitle == "Inspect homepage layout" && HomeComposer.linkedRealIds[optId] == 301)
        optStore.tasks.append(TaskItem(id: 301, title: "Inspect homepage layout", status: "working", project: "demo-app", need: "", updated: 2000))
        let deduped = AgentsPage.homeGroups(HomeComposer.visibleSessions(optStore.sessions)).agents
        precondition(deduped.map(\.focus.id) == [301, 300], "Real server task arriving must immediately deduplicate optimistic entry: \(deduped.map(\.focus.id))")
        // Failed send must immediately remove optimistic card.
        let failId = HomeComposer.beginOptimisticSession(in: optStore, text: "Will fail", files: [], folder: "", project: "")
        precondition(optStore.localSessions[failId]?.task.progress == "Starting…")
        HomeComposer.finishOptimisticSession(in: optStore, tempId: failId, ok: false, maxIdBefore: 301)
        precondition(optStore.localSessions[failId] == nil && HomeComposer.linkedRealIds[failId] == nil, "Failed Home send must clear optimistic entry immediately")
        // InfluenceDisclosureView: resolve full rule/memory titles, details, quotes, and bi-directional open targets.
        let infRaw = """
        {"items":[{"kind":"rule","id":14,"title":"Short fallback","default_action":"Skipped suite","changed_to":"Ran full suite","quote":"always verify"},{"kind":"memory","id":22,"title":"editor_pref","default_action":"Opened nano","changed_to":"Opened Neovim"},{"kind":"rule","id":999,"title":"Archived guidance","default_action":"Default","changed_to":"Adjusted"},{"kind":"memory","id":998,"default_action":"Old","changed_to":"New"}]}
        """
        let infItems = InfluenceDisclosureView.parseItems(infRaw)
        precondition(infItems.count == 4 && infItems[0].title == "Short fallback" && infItems[1].kind == "memory")
        let infRules = [RuleItem(id: 14, text: "Always run full test suite before finishing", scope: "", code: "")]
        let infFacts = [Fact(id: 0, memId: 22, section: "Facts", key: "preferred editor", value: "Neovim", group: "", origin: .empty)]
        let rDisp = InfluenceDisclosureView.resolveDisplay(infItems[0], rules: infRules, facts: infFacts)
        precondition(rDisp.title == "Always run full test suite before finishing" && rDisp.detail == "Global" && rDisp.quote == "always verify" && rDisp.target == "hive://settings?tab=rules")
        let mDisp = InfluenceDisclosureView.resolveDisplay(infItems[1], rules: infRules, facts: infFacts)
        precondition(mDisp.title == "preferred editor" && mDisp.detail == "Neovim" && mDisp.quote.isEmpty && mDisp.target == "hive://knowledge?tab=facts")
        let rFb = InfluenceDisclosureView.resolveDisplay(infItems[2], rules: infRules, facts: infFacts)
        precondition(rFb.title == "Archived guidance" && rFb.detail.isEmpty && rFb.target == "hive://settings?tab=rules")
        let mFb = InfluenceDisclosureView.resolveDisplay(infItems[3], rules: infRules, facts: infFacts)
        precondition(mFb.title == "Knowledge Base entry" && mFb.detail.isEmpty && mFb.target == "hive://knowledge?tab=facts")
        // Pending approval suppresses duplicate Workspace decision card & Waiting-on copy; long vs clipped prompts dedup; mixed external+checklist tasks stay visible.
        let aprOpt = ClarifyOption(index: 0, label: "Delete all", detail: "", recommended: true)
        let aprTask = TaskItem(id: 2328, title: "Delete old items", status: "needs", project: "", need: "Approve deleting all 74 old redundant items after verifying every kept item is safely organized into the 13 topic lists while all music lists remain untouched.", updated: 50, mode: "checklist", workspaceDecision: true, question: "Approve deleting all 74 old redundant items after verifying every kept item is safely organized into the 13 topic lists while all music lists remain untou...", agentId: 564, clarifyOptions: [aprOpt], clarifyTaskId: 2328, hasPendingApproval: true)
        let pendingApr = ApprovalItem(id: "apr-1", taskId: 2086, agentId: 564, tool: "publish_approval", action: "publish_action", summary: "Delete 74 items", targetApp: "Safari", targetUrl: "", status: "pending", taskTitle: "Cleanup", detail: nil)
        precondition(Composer.activeDecision(dashboard: true, sessionTask: aprTask, selectedOutcomeTask: aprTask, allTasks: [aprTask], answeredKey: nil, pendingApprovals: [pendingApr]) == nil, "Pending approval must suppress duplicate ComposerDecisionCard")
        var noFlagAprTask = aprTask; noFlagAprTask.hasPendingApproval = false
        precondition(Composer.activeDecision(dashboard: true, sessionTask: noFlagAprTask, selectedOutcomeTask: noFlagAprTask, allTasks: [noFlagAprTask], answeredKey: nil, pendingApprovals: [pendingApr]) == nil, "Matching session ApprovalItem must suppress duplicate ComposerDecisionCard")
        let aprWait = TaskOutcomeWorkspaceView.waitingDisplay(item: aprTask, detail: nil)
        precondition(aprWait.showWhy.isEmpty && aprWait.showNeed.isEmpty && !aprWait.hasClarifyCard, "Pending approval must suppress duplicate Waiting on section")
        let normalWait = TaskOutcomeWorkspaceView.waitingDisplay(item: noFlagAprTask, detail: nil)
        precondition(normalWait.showNeed.isEmpty && normalWait.hasClarifyCard, "Clipped clarify question must still deduplicate matching full Waiting on text")
        let extTask = TaskItem(id: 2331, title: "Redesign homepage", status: "working", project: "hive", need: "", updated: 60, mode: "external", agentId: 266)
        let mergedCk = TaskItem(id: 2303, title: "Create prototypes", status: "done", project: "hive", need: "", updated: 55, mode: "checklist", agentId: 266)
        let containerT = TaskItem(id: 2297, title: "Relay parent", status: "done", project: "hive", need: "", updated: 54, mode: "worker", agentId: 266)
        let visMixed = BoardSession.visiblePanelTasks(in: [extTask, mergedCk, containerT])
        precondition(visMixed.map(\.id) == [2331, 2303], "Merged checklist tasks must never hide external tasks in the sidebar, while still hiding worker containers: \(visMixed.map(\.id))")
        // AntigravityBridge: SQLite/pbtxt/cache title resolution, truncation matching, delivery advancement, attachment hints, and inbox-dirty signaling.
        let agyHome = FileManager.default.temporaryDirectory.appendingPathComponent("hive-agy-bridge-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: agyHome) }
        let agySid = "11111111-2222-3333-4444-555555555555", agySid2 = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
        try! FileManager.default.createDirectory(at: agyHome.appendingPathComponent(".gemini/antigravity/brain/\(agySid)"), withIntermediateDirectories: true)
        try! FileManager.default.createDirectory(at: agyHome.appendingPathComponent(".gemini/antigravity/annotations"), withIntermediateDirectories: true)
        try! "title: \"Review \\\"Live\\\" PRs\"\n".write(to: agyHome.appendingPathComponent(".gemini/antigravity/annotations/\(agySid).pbtxt"), atomically: true, encoding: .utf8)
        var sdb: OpaquePointer?
        precondition(sqlite3_open(agyHome.appendingPathComponent(".gemini/antigravity/conversation_summaries.db").path, &sdb) == SQLITE_OK)
        precondition(sqlite3_exec(sdb, "CREATE TABLE conversation_summaries(conversation_id TEXT, title TEXT, step_count INT, last_user_input_time TEXT, status TEXT); INSERT INTO conversation_summaries VALUES('\(agySid2)','Migrate Project To Cloudflare',12,'2026-12-25T05:00:00Z','CASCADE_RUN_STATUS_IDLE');", nil, nil, nil) == SQLITE_OK)
        sqlite3_close(sdb)
        precondition(AntigravityBridge.desktopSessionId(from: "antigravity:\(agySid)", home: agyHome.path) == agySid && AntigravityBridge.desktopSessionId(from: "antigravity:../bad", home: agyHome.path) == nil)
        precondition(AntigravityBridge.parseAnnotationTitle("title: \"Fix \\\"Chat\\\" Bug\" other: 1") == "Fix \"Chat\" Bug")
        let sqlRow = AntigravityBridge.summaryDbRow(for: agySid2, home: agyHome.path)
        precondition(sqlRow?.title == "Migrate Project To Cloudflare" && sqlRow?.stepCount == 12 && sqlRow?.status == "CASCADE_RUN_STATUS_IDLE")
        let cands = AntigravityBridge.candidateTitles(for: agySid2, fallbackTitles: ["Antigravity", "Hive", "Fallback Session"], home: agyHome.path, mapPath: agyHome.appendingPathComponent("missing.json").path)
        precondition(cands == ["Migrate Project To Cloudflare", "Fallback Session"], "SQLite title must rank first and generic titles must be filtered: \(cands)")
        precondition(AntigravityBridge.titlesMatch(windowTitle: "Migrate Project To Cloudf...", expected: "Migrate Project To Cloudflare") && AntigravityBridge.titlesMatch(windowTitle: "hive — Review \"Live\" PRs", expected: "Review \"Live\" PRs") && !AntigravityBridge.titlesMatch(windowTitle: "Antigravity", expected: "Antigravity") && !AntigravityBridge.titlesMatch(windowTitle: "Other Chat", expected: "Migrate Project To Cloudflare"))
        let snap0 = AntigravityBridge.ActivitySnapshot(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING")
        // Busy agent tool outputs growing transcriptSize/stepCount MUST NOT falsely confirm desktop_ui delivery (prevents silent drop of rapid messages).
        precondition(!AntigravityBridge.didAdvance(from: snap0, to: snap0) && !AntigravityBridge.didAdvance(from: snap0, to: .init(transcriptSize: 420, stepCount: 8, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING")))
        precondition(!AntigravityBridge.didAdvance(from: .init(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_IDLE"), to: .init(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING")))
        precondition(AntigravityBridge.didAdvance(from: snap0, to: .init(transcriptSize: 100, stepCount: 5, lastUserInputTime: "t2", status: "CASCADE_RUN_STATUS_RUNNING")))
        let txDir = agyHome.appendingPathComponent(".gemini/antigravity/brain/\(agySid)/.system_generated/logs")
        try! FileManager.default.createDirectory(at: txDir, withIntermediateDirectories: true)
        let txFile = txDir.appendingPathComponent("transcript.jsonl")
        let baseLine = "{\"type\":\"GENERIC\",\"content\":\"tool output\"}\n"
        try! baseLine.write(to: txFile, atomically: true, encoding: .utf8)
        let bSz = UInt64(baseLine.utf8.count)
        let toolLine = "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"thinking\"}\n"
        try! (baseLine + toolLine).write(to: txFile, atomically: true, encoding: .utf8)
        precondition(!AntigravityBridge.didAdvance(from: .init(transcriptSize: bSz, stepCount: 1, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), to: .init(transcriptSize: UInt64((baseLine + toolLine).utf8.count), stepCount: 2, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), sid: agySid, sentText: "sure this looks good", home: agyHome.path), "Tool/planner lines must NOT count as delivered USER_INPUT")
        let uiLine = "{\"type\":\"USER_INPUT\",\"content\":\"<USER_REQUEST>\\nsure this looks good\\n</USER_REQUEST>\"}\n"
        try! (baseLine + toolLine + uiLine).write(to: txFile, atomically: true, encoding: .utf8)
        precondition(AntigravityBridge.didAdvance(from: .init(transcriptSize: bSz, stepCount: 1, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), to: .init(transcriptSize: UInt64((baseLine + toolLine + uiLine).utf8.count), stepCount: 3, lastUserInputTime: "t1", status: "CASCADE_RUN_STATUS_RUNNING"), sid: agySid, sentText: "sure this looks good", home: agyHome.path), "Matching appended USER_INPUT must confirm desktop_ui delivery")
        let dirtyPath = agyHome.appendingPathComponent("inbox-dirty.json").path
        AntigravityBridge.markInboxDirty(agentName: "antigravity:\(agySid)", path: dirtyPath, nowMs: 12345)
        let dirtyDict = (try? JSONDecoder().decode([String: Int64].self, from: Data(contentsOf: URL(fileURLWithPath: dirtyPath)))) ?? [:]
        precondition(dirtyDict[agySid] == 12345 && AntigravityBridge.appendLocalAttachmentHints(text: "Hi", localFiles: [tmpImg]).contains("Local attachment on Mac: \(tmpImg.path)"))
        // Honest active-vs-wait timing and owner tasks queue in unified interface:
        let fStore = IdeStore(defaults: defaults, startPolling: false)
        let own1 = TaskItem(id: 26171, title: "Write weekly summary", status: "open", project: "demo-app", need: "", updated: 500, estimatedMins: 30, assignee: "owner")
        let own2 = TaskItem(id: 26172, title: "Pay invoice", status: "waiting_on", project: "demo-app", need: "", updated: 400, assignee: "owner")
        let agWait = TaskItem(id: 26173, title: "Ship release notes", status: "needs", project: "demo-app", need: "Approve draft", updated: 600, startedAt: 1000, activeMins: 5.0, humanWaitMins: 37.5, timingPaused: true)
        let agWork = TaskItem(id: 26174, title: "Run checks", status: "working", project: "demo-app", need: "", updated: 700, startedAt: 1000, activeMins: 3.0)
        precondition(agWait.honestTiming(nowMs: 3_000_000) == ("5m active", "Waiting on you") && agWait.timingBadge(nowMs: 3_000_000) == "5m active — Waiting on you")
        fStore.tasks = [own1, own2, agWait, agWork]
        precondition(fStore.tasks.filter(\.isOwnerTask).map(\.id) == [26171, 26172])
        // Resumed working task must preserve full existing outcome while surfacing progress separately; subagent steps deduplicate & surface active card.
        let resItem = TaskItem(id: 26840, title: "Diagnose plateau", status: "working", project: "demo-app", need: "", updated: 5000, outcome: "Summary diagnosis", progress: "Running follow-up check")
        let resDet = TaskOutcomeDetail(id: 26840, title: "Diagnose plateau", status: "working", quote: "", outcome: "Full root-cause diagnosis with metrics and verified fix.", outcomeHtml: "", outcomeDiff: "", why: "", need: "", updated: 5000, reviewedAt: 0, steps: [
            TaskLogStep(id: 1, at: 4000, who: "subagent", text: "{\"id\":\"call_s1\",\"call_id\":\"call_s1\",\"name\":\"SvelteKit Engineer\",\"status\":\"working\",\"prompt\":\"Complete Stage 2 SvelteKit SSR migration\"}"),
            TaskLogStep(id: 2, at: 4500, who: "subagent", text: "{\"id\":\"sub-uuid-7\",\"call_id\":\"call_s1\",\"name\":\"SvelteKit Engineer\",\"status\":\"working\",\"prompt\":\"Complete Stage 2 SvelteKit SSR migration\",\"summary\":\"Editing src/App.svelte\"}"),
            TaskLogStep(id: 3, at: 4600, who: "tool-item", text: "{\"tool\":\"mac_shell\",\"status\":\"completed\"}"),
        ])
        let resDisp = TaskOutcomeWorkspaceView.waitingDisplay(item: resItem, detail: resDet), resNoDet = TaskOutcomeWorkspaceView.waitingDisplay(item: resItem, detail: nil)
        precondition(resDisp.bodyText == "Full root-cause diagnosis with metrics and verified fix." && resDisp.liveProgress == "Running follow-up check" && resNoDet.bodyText == "Summary diagnosis" && resNoDet.liveProgress == "Running follow-up check")
        let liveSub = SubagentItem(id: "sub-uuid-7", kind: "inner", name: "SvelteKit Engineer", status: "working", prompt: "Complete Stage 2 SvelteKit SSR migration", summary: "Running npm test", activity: "Running npm test", device: "Mac", model: "", effort: "", taskId: 0, updated: 4900, hasHistory: true)
        let folded = TaskOutcomeWorkspaceView.foldSteps(for: resItem, detail: resDet, sessionSubagents: [liveSub])
        precondition(folded.rows.count == 2 && folded.activeSubs.count == 1 && folded.activeSubs[0].id == "sub-uuid-7" && folded.activeSubs[0].liveLine == "Running npm test")
        let doneSub = SubagentItem(id: "sub-uuid-7", kind: "inner", name: "SvelteKit Engineer", status: "done", prompt: "Complete Stage 2 SvelteKit SSR migration", summary: "All checks green", activity: "All checks green", device: "Mac", model: "", effort: "", taskId: 0, updated: 5100, hasHistory: true)
        precondition(TaskOutcomeWorkspaceView.foldSteps(for: resItem, detail: resDet, sessionSubagents: [doneSub]).activeSubs.isEmpty)
        // Per-task inline decision isolation: viewing T_other or a task with mismatched clarifyTaskId NEVER renders T_waiting's decision card.
        let isoOpt = ClarifyOption(index: 0, label: "Ship now", detail: "Deploy immediately", recommended: true)
        let tWaiting = TaskItem(id: 28831, title: "Confirm deploy", status: "needs", project: "demo-app", need: "Ship this release?", updated: 6000, mode: "checklist", workspaceDecision: true, question: "Ship this release?", agentId: 77, clarifyOptions: [isoOpt], clarifyTaskId: 28831)
        let tOther = TaskItem(id: 28832, title: "Inspect metrics", status: "done", project: "demo-app", need: "", updated: 6100, outcome: "All metrics green.", mode: "checklist", agentId: 77)
        let tMismatched = TaskItem(id: 28833, title: "Other wait", status: "needs", project: "demo-app", need: "Paste token", updated: 6050, mode: "checklist", workspaceDecision: true, question: "Ship this release?", agentId: 77, clarifyOptions: [isoOpt], clarifyTaskId: 28831)
        let isoAll = [tWaiting, tOther, tMismatched]
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tWaiting, dashboard: true, allTasks: isoAll, answeredKey: nil)?.id == 28831, "Waiting task must render its own inline decision card")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tOther, dashboard: true, allTasks: isoAll, answeredKey: nil) == nil, "Viewing T_other must NEVER render T_waiting's decision card")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tMismatched, dashboard: true, allTasks: isoAll, answeredKey: nil) == nil && !TaskOutcomeWorkspaceView.waitingDisplay(item: tMismatched, detail: nil).hasClarifyCard, "Mismatched clarifyTaskId must NEVER render another task's decision card")
        // Fast-typing burst coalescing invariants
        precondition(ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "", next: "a", elapsedSinceLastEdit: 0.01, deferredDuration: 0), "Empty->non-empty must sync immediately")
        precondition(!ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "a", next: "ab", elapsedSinceLastEdit: 0.03, deferredDuration: 0.03), "Rapid burst keystrokes must coalesce instead of triggering full SwiftUI re-render per char")
        precondition(ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "a", next: "abcdefgh", elapsedSinceLastEdit: 0.03, deferredDuration: 0.30), "Burst checkpoint must sync after max defer window")
        // Never-override-while-viewing + append-only outcome revision switcher
        let parsedRevs = TaskOutcomeRevision.parseList([["id": 501, "rev": 1, "at": Int64(100_000), "status": "done", "why": "", "need": "", "outcome": "Draft v1 analysis", "outcome_html": "<div>v1</div>", "outcome_diff": "diff --git a/v1 b/v1\n@@ -1 +1 @@\n-a\n+b", "is_current": false], ["id": 0, "rev": 2, "at": Int64(400_000), "status": "done", "why": "", "need": "", "outcome": "Updated v2 analysis", "outcome_html": "<div>v2</div>", "outcome_diff": "", "is_current": true]])
        let pinnedV1 = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 1, showAll: false), switchedV2 = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 2, showAll: false), allRevs = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 1, showAll: true), freshDef = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: nil, showAll: false)
        let h1 = TaskOutcomeWorkspaceView.revisionHeaderLabel(rev: parsedRevs[0], isLatest: false, nowMs: 400_000), h2 = TaskOutcomeWorkspaceView.revisionHeaderLabel(rev: parsedRevs[1], isLatest: true, nowMs: 400_000)
        precondition(TaskOutcomeRevision.parseList(nil).isEmpty && parsedRevs.count == 2 && parsedRevs[0].id == 501 && !parsedRevs[0].isCurrent && parsedRevs[1].id == 0 && parsedRevs[1].isCurrent, "TaskOutcomeRevision.parseList must parse archived and current revisions chronologically")
        precondition(pinnedV1.displayed?.rev == 1 && pinnedV1.displayed?.outcome == "Draft v1 analysis" && pinnedV1.hasNewerUpdate && !pinnedV1.showAll && switchedV2.displayed?.rev == 2 && !switchedV2.hasNewerUpdate && freshDef.displayed?.rev == 2 && !freshDef.hasNewerUpdate, "Pin-while-viewing must hold v1 with hasNewerUpdate when v2 arrives and switch cleanly to v2")
        precondition(allRevs.showAll && !allRevs.hasNewerUpdate && allRevs.history.map(\.rev) == [1, 2] && h1 == "v1 — 5m ago" && h2 == "Latest — now" && !h1.contains("·") && !h2.contains("·"), "All (N) must keep chronological order and calm em-dash headers: \(h1) | \(h2)")
        // Structured Multi-Field Review + Calm Rail v5 unit tests
        let rawClarify: [String: Any] = ["id": 91, "task_id": 28741, "question": "Confirm release parameters", "why": "Double-check before rollout", "submit_label": "Approve defaults", "fields": [["id": "env", "label": "Target environment", "kind": "choice", "options": [["label": "Staging"], ["label": "Production"]], "default": "Staging", "hint": "Rollout target"], ["id": "org", "label": "Org slug", "kind": "text", "default": "", "placeholder": "org-acme", "required": true], ["id": "notify", "label": "Notify Slack", "kind": "toggle", "default_value": true], ["id": "channels", "label": "Channels", "kind": "multi", "options": ["Web", "Mac", "iOS"], "default": ["Mac"]], ["id": "ack", "label": "Checked diff", "kind": "confirm", "default": false, "required": true]]]
        let parsedClarify = ClarifyPrompt.parse(rawClarify)
        precondition(parsedClarify != nil && parsedClarify!.id == 91 && parsedClarify!.taskId == 28741 && parsedClarify!.fields.count == 5 && parsedClarify!.fields[0].options == ["Staging", "Production"] && parsedClarify!.fields[2].defaultValue == "true" && parsedClarify!.fields[3].defaultValue == "Mac")
        var revState = StructuredReviewState(fields: parsedClarify!.fields)
        precondition(!revState.isModified && !revState.canSubmit && revState.missingRequiredFields.map(\.id) == ["org", "ack"])
        revState.setValue("org-hive", for: "org"); revState.setBool(true, for: "ack"); revState.setValue("Production", for: "env"); revState.toggleMultiOption("iOS", for: "channels")
        let revSummary = revState.formattedSummary(note: "Ship after QA"), revAnswers = revState.answersPayload()
        precondition(revState.isModified && revState.editedCount == 4 && revState.canSubmit && revState.filledCount == 5 && revAnswers["env"] == "Production" && revAnswers["channels"] == "Mac, iOS" && revSummary.contains("- Target environment: Production") && revSummary.contains("- Notify Slack: Yes") && revSummary.contains("- Checked diff: Confirmed") && revSummary.contains("Note: Ship after QA"))
        revState.resetToDefaults(); precondition(!revState.isModified)
        let tStruct = TaskItem(id: 28741, title: "[blocked] Ship release", status: "needs", project: "hive-app", need: "Review params", updated: 7000, mode: "checklist", workspaceDecision: false, question: "Confirm release parameters", clarifyTaskId: 28741, clarifyId: 91, clarifyFields: parsedClarify!.fields)
        let tExt = TaskItem(id: 28781, title: "External Codex run", status: "working", project: "hive-app", need: "", updated: 7100, mode: "external", agentRole: "external", agentName: "codex:abc")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tStruct, dashboard: true, allTasks: [tStruct], answeredKey: nil)?.id == 28741 && TaskOutcomeWorkspaceView.waitingDisplay(item: tStruct, detail: nil).hasClarifyCard)
        // Unified interface: distinct task titles (never repeating sessionTitle), agent session grouping, and canonical project slugs
        let tSibling1 = TaskItem(id: 28782, title: "Fix camera alignment drift", status: "working", project: "/tmp/demo-app", need: "", updated: 7200, sessionTitle: "Shared Session Heading", mode: "external", agentId: 90, agentRole: "external", agentName: "codex:abc")
        let tSibling2 = TaskItem(id: 28783, title: "Add unit test coverage", status: "open", project: "Demo App", need: "", updated: 7150, sessionTitle: "Shared Session Heading", mode: "external", agentId: 90, agentRole: "external", agentName: "codex:abc")
        precondition(CalmRailModel.readableColumnMaxWidth == 740 && CalmRailModel.transferButtonLabel(for: tExt) == "Transfer to Hive" && CalmRailModel.transferDirection(for: tExt) == "to_hive" && CalmRailModel.transferButtonLabel(for: tStruct) == nil && CalmRailModel.transferDirection(for: tStruct) == nil)
        let rtCloudRun = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28790, title: "Cloud work", status: "working", project: "hive-app", need: "", updated: 7200, device: "Cloud VM · hive-vm"))
        let rtCloudMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28791, title: "Cloud mac", status: "working", project: "hive-app", need: "", updated: 7200, device: "Cloud VM · hive-vm → Owner MacBook"))
        let rtCloudIdle = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28792, title: "Cloud idle", status: "done", project: "hive-app", need: "", updated: 7200, device: "Cloud VM"))
        let rtCloudWait = CalmRailModel.sessionRuntimeStatus(for: tStruct, tasks: [tStruct], vmConnected: true)
        let rtCloudErr = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28793, title: "Cloud err", status: "needs", project: "hive-app", need: "Fix", updated: 7200, device: "Cloud VM", needsIsError: true))
        let rtLocalMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28794, title: "Mac work", status: "working", project: "hive-app", need: "", updated: 7200, device: "This Mac"))
        let rtExtMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28795, title: "Ext mac", status: "working", project: "hive-app", need: "", updated: 7200, mode: "external", device: "Owner MacBook", agentRole: "external"))
        let rtExtLocal = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28796, title: "Ext local", status: "done", project: "hive-app", need: "", updated: 7200, mode: "external", agentRole: "external"))
        let rtNoLoc = CalmRailModel.sessionRuntimeStatus(for: tStruct, tasks: [tStruct], vmConnected: false)
        precondition(rtCloudRun.label == "Running in Cloud" && rtCloudRun.isCloud && rtCloudRun.isRunning && rtCloudRun.tone == .running && !rtCloudRun.label.contains("·"))
        precondition(rtCloudMac.label == "Running in Cloud + Mac" && rtCloudMac.isCloud && rtCloudMac.isRunning)
        precondition(rtCloudIdle.label == "Idle in Cloud" && rtCloudIdle.isCloud && !rtCloudIdle.isRunning && rtCloudIdle.tone == .neutral)
        precondition(rtCloudWait.label == "Waiting in Cloud" && rtCloudWait.isCloud && rtCloudWait.tone == .waiting)
        precondition(rtCloudErr.label == "Needs attention in Cloud" && rtCloudErr.isCloud && rtCloudErr.tone == .alert)
        precondition(rtLocalMac.label == "Running on Mac" && !rtLocalMac.isCloud && rtLocalMac.isRunning)
        precondition(rtExtMac.label == "Running on Mac" && !rtExtMac.isCloud && rtExtMac.isRunning)
        precondition(rtExtLocal.label == "Idle locally" && !rtExtLocal.isCloud && !rtExtLocal.isRunning)
        precondition(rtNoLoc.label == "Waiting" && rtNoLoc.location.isEmpty && !rtNoLoc.isCloud)
        let crMeta1 = CalmRailModel.rowMeta(for: tStruct, now: 8000, projectLabel: "Hive"), crMeta2 = CalmRailModel.rowMeta(for: tExt, now: 8000, projectLabel: "Hive")
        let sibMeta1 = CalmRailModel.rowMeta(for: tSibling1, now: 8000), sibMeta2 = CalmRailModel.rowMeta(for: tSibling2, now: 8000)
        let regProjs = [ProjectItem(slug: "hive-app", title: "Hive", path: "/tmp"), ProjectItem(slug: "demo-app", title: "Demo App", path: "/tmp/demo-app")]
        let crProjs = CalmRailModel.buildProjects(tasks: [tStruct, tExt, tSibling1, tSibling2], projects: regProjs)
        let ownerProjTask = TaskItem(id: 28784, title: "Sign off launch copy", status: "open", project: "demo-app", need: "", updated: 7100, assignee: "owner")
        let builtAgents = CalmRailModel.buildProjectAgents([tSibling1, tSibling2, tStruct, ownerProjTask], projects: regProjs)
        let crViews = CalmRailModel.buildViews(objects: [ObjectItem(["id": 1, "kind": "life_goal", "title": "Ship Calm Rail", "summary": "v5", "scope": "personal", "status": "active", "updated_at": Int64(7000)])], facts: [], now: 8000)
        precondition(sibMeta1.title == "Fix camera alignment drift" && sibMeta2.title == "Add unit test coverage" && sibMeta1.title != sibMeta2.title, "Sibling tasks in the same agent session must render their own distinct task titles, never the repeated sessionTitle")
        precondition(CalmRailModel.canonicalProjectSlug("/tmp/demo-app", projects: regProjs) == "demo-app" && CalmRailModel.canonicalProjectSlug("Demo App", projects: regProjs) == "demo-app")
        precondition(builtAgents.agents.count == 2 && builtAgents.taskCount == 3, "Project must list all clickable agent sessions (including 1-task sessions) excluding owner tasks")
        let sharedAg = builtAgents.agents.first(where: { $0.id == tSibling1.groupKey })!
        precondition(sharedAg.title == "Shared Session Heading" && sharedAg.tasks.map(\.id) == [28782, 28783], "Agent session must preserve stable founding sessionTitle across sibling tasks")
        let agMetaWait = CalmRailModel.agentRowRightMeta(for: builtAgents.agents.first(where: { $0.waitingCount > 0 })!, now: 8000)
        let agMetaWork = CalmRailModel.agentRowRightMeta(for: sharedAg, now: 8000)
        precondition(agMetaWait.isException && agMetaWait.text == "Waiting" && !agMetaWork.isException && agMetaWork.text == "Running, 2 tasks" && !agMetaWork.text.contains("·"))
        // Unread green dot vs read done dimming + shared session draft across sibling tasks
        let tDoneUnread = TaskItem(id: 30511, title: "Unread completed task", status: "done", project: "demo-app", need: "", updated: 9000, mode: "external", agentId: 91, agentRole: "external", agentName: "antigravity:sess1", reviewedAt: 0)
        let tDoneRead = TaskItem(id: 30512, title: "Already read task", status: "done", project: "demo-app", need: "", updated: 9000, mode: "external", agentId: 91, agentRole: "external", agentName: "antigravity:sess1", reviewedAt: 9000)
        let tNeedsErr = TaskItem(id: 30513, title: "Failed run", status: "needs", project: "demo-app", need: "Retry", updated: 9000, needsIsError: true)
        precondition(TaskStatusIcon(task: tDoneUnread).kind == .unreadDone && !CalmRailModel.taskRowIsReadDone(tDoneUnread), "Unread done task must show green badge and bright title")
        precondition(TaskStatusIcon(task: tDoneRead).kind == .readDone && CalmRailModel.taskRowIsReadDone(tDoneRead), "Read done task must show dim check and soften title")
        precondition(TaskStatusIcon(task: tNeedsErr).kind == .error && TaskStatusIcon(task: tStruct).kind == .waiting && TaskStatusIcon(task: tExt).kind == .running)
        let agUnread = CalmRailModel.buildProjectAgents([tDoneUnread], projects: regProjs).agents[0]
        let agRead = CalmRailModel.buildProjectAgents([tDoneRead], projects: regProjs).agents[0]
        precondition(agUnread.unreadDoneCount == 1 && CalmRailModel.agentStatusGlyph(for: agUnread) == .unreadDone && agRead.unreadDoneCount == 0 && CalmRailModel.agentStatusGlyph(for: agRead) == .readDone, "Agent session row must clear green badge once all completed tasks are read")
        let sessDraftSuite = "hive-session-draft-\(UUID().uuidString)"
        let sessDraftDefaults = UserDefaults(suiteName: sessDraftSuite)!
        defer { sessDraftDefaults.removePersistentDomain(forName: sessDraftSuite) }
        let sds = IdeStore(defaults: sessDraftDefaults, startPolling: false)
        sds.tasks = [tDoneUnread, tDoneRead]
        sds.open(task: 30511)
        precondition(sds.activeDraftKey == "session:x:antigravity:sess1", "Tasks in an agent session must share a session-scoped draft key")
        sds.input = "Draft while reading task 1"
        sds.open(task: 30512)
        precondition(sds.activeDraftKey == "session:x:antigravity:sess1" && sds.input == "Draft while reading task 1", "Clicking another task in the same agent session must keep the composer draft intact")
        sds.markPanelTaskReadImmediately(30511, persist: false, nowMs: 9500)
        precondition(!IdeStore.isPanelTaskUnread(sds.tasks[0]) && TaskStatusIcon(task: sds.tasks[0]).kind == .readDone && CalmRailModel.taskRowIsReadDone(sds.tasks[0]), "Marking a task read must immediately turn off its green badge")
        sds.openHive()
        precondition(sds.activeDraftKey == "chat:new" && sds.input == "", "Returning to Home must isolate the agent session draft")
        // Task-detail composer draft isolation (typing/dictating in task overlay never overwrites or clears session draft)
        sds.open(task: 30511)
        sds.input = "Project page draft"
        sds.setActiveTaskDraft(30512)
        precondition(sds.activeDraftKey == "task:30512", "Opening task detail must switch activeDraftKey to task:<id>")
        precondition(sds.draftAliasKeys(for: "task:30512") == ["task:30512"], "task:<id> draft key must never alias session or chat keys")
        let taskBinding = sds.draftBinding(for: "task:30512")
        taskBinding.wrappedValue = "Task 30512 reply"
        precondition(sds.input == "Project page draft" && sds.draft(for: "task:30512") == "Task 30512 reply" && sds.draft(for: "session:x:antigravity:sess1") == "Project page draft", "Typing in task detail must never leak into project page s.input or session draft")
        sds.appendDictatedText("dictated note", forKey: sds.activeDraftKey)
        precondition(sds.input == "Project page draft" && sds.draft(for: "task:30512").contains("dictated note"), "Voice dictation in task detail must append only to task:<id>")
        sds.clearDraftNow("task:30512")
        precondition(sds.draft(for: "task:30512") == "" && sds.input == "Project page draft" && sds.draft(for: "session:x:antigravity:sess1") == "Project page draft", "Clearing/sending task detail draft must never clear project page draft")
        sds.setActiveTaskDraft(nil)
        precondition(sds.activeDraftKey == "session:x:antigravity:sess1" && sds.input == "Project page draft", "Closing task detail must restore project activeDraftKey cleanly")
        // Task status glyph distinctness (running spinner vs unread green checkmark vs read dim checkmark vs amber waiting)
        precondition(TaskStatusIcon(task: tExt).kind == .running, "Running task must show spinning ring glyph")
        precondition(TaskStatusIcon(task: tDoneUnread).kind == .unreadDone, "Unread done task must show emerald checkmark badge glyph")
        precondition(TaskStatusIcon(task: tDoneRead).kind == .readDone, "Read done task must show dim checkmark glyph")
        precondition(TaskStatusIcon(task: tStruct).kind == .waiting && TaskStatusIcon(task: tNeedsErr).kind == .error, "Waiting/error tasks must use distinct waiting/error glyphs")
        // Prompts-first 4-tab filter (Prompts, Not started, In progress, Done), General 3-tab fallback, legacy migration
        let fTabs1 = CalmRailModel.taskFilterTabs(notStarted: 1, inProgress: 2, unread: 1, done: 3)
        let fTabsGen = CalmRailModel.taskFilterTabs(notStarted: 1, inProgress: 2, unread: 1, done: 3, includePrompts: false)
        precondition(fTabs1.map(\.id) == ["prompts", "not_started", "in_progress", "done"] && fTabsGen.map(\.label) == ["Not started 1", "In progress 2", "Done 1"] && CalmRailModel.taskFilterTabs(notStarted: 1, inProgress: 2, unread: 0, done: 3, includePrompts: false).last?.label == "Done" && CalmRailModel.taskFilterTabs(notStarted: 0, inProgress: 0, unread: 0, done: 0, includePrompts: false).isEmpty)
        precondition(CalmRailModel.effectiveTaskFilter(current: "all", tabs: fTabs1) == "prompts" && CalmRailModel.effectiveTaskFilter(current: "all", tabs: fTabsGen) == "done" && CalmRailModel.effectiveTaskFilter(current: "unread", tabs: fTabsGen) == "done")
        let depTask = TaskItem(id: 39001, title: "Dep open", status: "open", project: "demo-app", need: "", updated: 1, dependsOn: [39000])
        let waitOnTask = TaskItem(id: 39002, title: "Waiting on", status: "waiting_on", project: "demo-app", need: "", updated: 1)
        let activeOpen = TaskItem(id: 39003, title: "Plain open", status: "open", project: "demo-app", need: "", updated: 1)
        precondition(CalmRailModel.isTaskNotStarted(depTask) && CalmRailModel.isTaskNotStarted(waitOnTask) && CalmRailModel.isTaskNotStarted(activeOpen), "Not started must include non-working open/queued/waiting_on/paused tasks")
        precondition(!CalmRailModel.isTaskInProgress(depTask) && !CalmRailModel.isTaskInProgress(activeOpen) && CalmRailModel.isTaskInProgress(tExt) && !CalmRailModel.isTaskInProgress(tDoneUnread), "In progress must strictly include working tasks only")
        precondition(CalmRailModel.matchesTaskFilter(tDoneUnread, filter: "done") && CalmRailModel.matchesTaskFilter(tDoneRead, filter: "done"), "Unified Done filter must include both unread and read completed tasks")
        precondition(CalmRailModel.sortDoneTasks([tDoneRead, tDoneUnread]).map(\.id) == [tDoneUnread.id, tDoneRead.id], "Unified Done must float unread completed tasks to top")
        // Subagent-backed waiting_on -> In progress + clear blocker labels
        let subWork4318 = TaskItem(id: 4327, title: "Fix cards", status: "working", project: "alpha-app", need: "", updated: 500, sessionTitle: "AlphaApp Worker", mode: "subagent", parentTaskId: 4300, agentRole: "subagent")
        let ckBacked4318 = TaskItem(id: 4314, title: "Fix ranking card", status: "waiting_on", project: "alpha-app", need: "", updated: 400, mode: "checklist", dependsOn: [4327], dependsOnTitles: ["AlphaApp Worker"])
        let ckBlocked4318 = TaskItem(id: 4320, title: "Deploy TestFlight", status: "waiting_on", project: "alpha-app", need: "", updated: 300, mode: "checklist", dependsOn: [4321], dependsOnTitles: ["iPhone fix"])
        let all4318 = [subWork4318, ckBacked4318, ckBlocked4318]
        precondition(CalmRailModel.isSubagentBackedWorking(ckBacked4318, allTasks: all4318) && CalmRailModel.isTaskInProgress(ckBacked4318, allTasks: all4318) && !CalmRailModel.isTaskNotStarted(ckBacked4318, allTasks: all4318), "subagent-backed waiting_on must classify as In progress")
        precondition(!CalmRailModel.isTaskInProgress(ckBlocked4318, allTasks: all4318) && CalmRailModel.isTaskNotStarted(ckBlocked4318, allTasks: all4318), "genuinely blocked waiting_on stays in Not started")
        precondition(CalmRailModel.waitingBlockerLabel(for: ckBacked4318, allTasks: all4318) == "Running: AlphaApp Worker" && CalmRailModel.waitingBlockerLabel(for: ckBlocked4318, allTasks: all4318) == "Waiting on iPhone fix", "blocker labels must be explicit")
        // Wall-clock elapsed timing (prioritized over fragmented activeMins, zero generic / ~est on active tasks) & strict subagent progress isolation
        let nowDur: Int64 = 1_700_000_000_000
        let durOpen = TaskItem(id: 43711, title: "Queued", status: "open", project: "hive", need: "", updated: nowDur, estimatedMins: 22)
        let durWork = TaskItem(id: 43712, title: "Working", status: "working", project: "hive", need: "", updated: nowDur - 9 * 60_000, estimatedMins: 10, startedAt: nowDur - 21 * 60_000, activeMins: 6.0)
        let durSub = SubagentItem(["id": "task:43799", "name": "Panel Rail Worker", "status": "working", "task_id": 43799, "activity": "Editing plannerPageLayout.css", "prompt": "Long prompt", "started_at": nowDur - 25 * 60_000, "target_task_ids": [43712]])
        let durDone = TaskItem(id: 43713, title: "Done", status: "done", project: "hive", need: "", updated: nowDur - 4 * 60_000, estimatedMins: 15, startedAt: nowDur - 10 * 60_000, completedAt: nowDur - 4 * 60_000, activeMins: 2.0)
        let durPolluted = TaskItem(id: 43714, title: "Widen panel", status: "working", project: "hive", need: "", updated: nowDur, outcome: "Queued unrelated sibling task.", progress: "Waiting on subagents — Queued unrelated sibling task.", mode: "checklist")
        precondition(CalmRailModel.compactDurationSummary(for: durOpen, now: nowDur) == "~22m" && CalmRailModel.compactDurationSummary(for: durWork, now: nowDur) == "21m" && CalmRailModel.compactDurationSummary(for: durWork, now: nowDur, allTasks: [durWork], subagents: [durSub]) == "25m" && CalmRailModel.compactDurationSummary(for: durDone, now: nowDur) == "Took 6m" && durWork.honestTiming(nowMs: nowDur).active == "21m active" && durWork.timingBadge(nowMs: nowDur) == "Elapsed 21m" && TaskOutcomeWorkspaceView.waitingDisplay(item: durPolluted, detail: nil).bodyText.isEmpty && TaskOutcomeWorkspaceView.waitingDisplay(item: durPolluted, detail: nil).liveProgress.isEmpty && TaskOutcomeWorkspaceView.strictSubagentLiveLine(durSub, taskTitle: "Widen panel") == "Editing plannerPageLayout.css", "wall-clock elapsed time & strict subagent progress isolation failed")
        // Direct 1-hop follow-up threads (never merge cousins sharing absent threadRootId or 2-hop chains)
        let thRoot = TaskItem(id: 7000, title: "Ship v3", status: "done", project: "hive", need: "", updated: 100, mode: "checklist", reviewedAt: 200, threadRootId: 7000)
        let thC1 = TaskItem(id: 7001, title: "Ship v3.1", status: "done", project: "hive", need: "", updated: 200, mode: "checklist", reviewedAt: 300, followsUpId: 7000, threadRootId: 7000)
        var thC2 = TaskItem(id: 7002, title: "Ship v3.2", status: "done", project: "hive", need: "", updated: 300, mode: "checklist", reviewedAt: 0, followsUpId: 7000, threadRootId: 7000)
        let thActive = CalmRailModel.groupFollowUpThreads([thRoot, thC1, thC2])
        precondition(thActive.count == 1 && thActive[0].parent.id == 7000 && thActive[0].children.map(\.id) == [7001, 7002] && thActive[0].rolledGlyph == .unreadDone && thActive[0].expanded, "unread follow-up child must roll up unreadDone and auto-expand")
        thC2.reviewedAt = 400
        let thCollapsed = CalmRailModel.groupFollowUpThreads([thRoot, thC1, thC2]), thGC = TaskItem(id: 7003, title: "Ship v3.1b", status: "done", project: "hive", need: "", updated: 400, mode: "checklist", reviewedAt: 450, followsUpId: 7001, threadRootId: 7000), thSep = CalmRailModel.groupFollowUpThreads([TaskItem(id: 4500, title: "Landing", status: "done", project: "bm", need: "", updated: 10, mode: "checklist", followsUpId: 4400, threadRootId: 3666), TaskItem(id: 4628, title: "Sign in", status: "done", project: "bm", need: "", updated: 20, mode: "checklist", followsUpId: 4554, threadRootId: 3666), TaskItem(id: 4753, title: "Sign in fix", status: "done", project: "bm", need: "", updated: 30, mode: "checklist", followsUpId: 4628, threadRootId: 3666)])
        precondition(thCollapsed[0].rolledGlyph == .readDone && !thCollapsed[0].expanded && CalmRailModel.groupFollowUpThreads([thRoot, thC1, thGC]).count == 2 && thSep.count == 2 && thSep[0].children.isEmpty && thSep[1].parent.id == 4628 && thSep[1].children.map(\.id) == [4753], "collapse read-done, cap at 1-hop, and never lump cousins sharing absent threadRootId")
        // Unified single Send composer chip for structured review & detach
        let chipStore = IdeStore(defaults: defaults, startPolling: false)
        precondition(chipStore.activeClarifyChip(for: tStruct)?.label == "✓ 5 choices selected", "structured review must attach removable choices chip to unified Send composer")
        chipStore.detachClarifyChoices(for: tStruct.id)
        precondition(chipStore.activeClarifyChip(for: tStruct) == nil, "clicking x must detach choices chip for plain follow-up")
        // Hidden session-root anchor, completed idle vs paused idle, and Paused status label
        let rootIdleAnchor = TaskItem(id: 39691, title: "Font ML", status: "idle", project: "font-ml", need: "", updated: 1000, mode: "direct")
        let ckLive = TaskItem(id: 39692, title: "Train glyph CNN", status: "working", project: "font-ml", need: "", updated: 2000, mode: "checklist")
        let ckIdleDone = TaskItem(id: 39693, title: "Export weights", status: "idle", project: "font-ml", need: "", updated: 2500, outcome: "Saved model.pt", mode: "checklist", completedAt: 2500)
        let ckIdlePaused = TaskItem(id: 39694, title: "Eval fonts", status: "idle", project: "font-ml", need: "", updated: 2600, mode: "checklist")
        let rootActive = TaskItem(id: 39695, title: "Active root", status: "working", project: "font-ml", need: "", updated: 2700, mode: "worker")
        precondition(CalmRailModel.filterVisibleSessionTasks([rootIdleAnchor, ckLive, ckIdleDone]).map(\.id) == [39692, 39693], "Idle direct root anchor must hide when checklist tasks exist")
        precondition(CalmRailModel.filterVisibleSessionTasks([rootIdleAnchor]).map(\.id) == [39691], "Solo direct session without checklist must remain visible")
        precondition(CalmRailModel.filterVisibleSessionTasks([rootActive, ckIdleDone]).map(\.id) == [39695, 39693], "Active root anchor stays visible when no checklist task is active")
        precondition(CalmRailModel.filterVisibleSessionTasks([rootActive, ckLive]).map(\.id) == [39692], "Root anchor hides when a checklist task is active")
        precondition(CalmRailModel.isTaskDone(ckIdleDone) && CalmRailModel.isTaskUnreadDone(ckIdleDone) && !CalmRailModel.isTaskInProgress(ckIdleDone) && ckIdleDone.statusLabel == "Done" && CalmRailModel.taskGlyph(for: ckIdleDone) == .unreadDone, "Completed idle task must classify as Done/Unread with checkmark glyph")
        precondition(!CalmRailModel.isTaskDone(ckIdlePaused) && !CalmRailModel.isTaskInProgress(ckIdlePaused) && CalmRailModel.isTaskNotStarted(ckIdlePaused) && ckIdlePaused.statusLabel == "Paused" && CalmRailModel.rowMeta(for: ckIdlePaused, now: 9000).rightText == "Paused", "Non-completed idle task must display Paused and stay out of In progress")
        let subHandoff = AgentMessage.parse(ChatEntry(id: 9901, who: "worker #234", text: "[handoff:artifact from subagent #234 (Render Visual Mockups)]: Saved PNG", originTask: 0, at: 1000))
        precondition(subHandoff?.isSubagent == true && subHandoff?.senderLabel == "Render Visual Mockups" && subHandoff?.sourceTaskId == 234, "subagent handoff must attribute subagent title, never parent project slug")
        let crossHandoff = AgentMessage.parse(ChatEntry(id: 9902, who: "worker #240", text: "[handoff:fact from worker #240]: Pushed main", originTask: 0, at: 1000), titleForTask: { $0 == 240 ? "hive" : "" })
        precondition(crossHandoff?.isSubagent == false && crossHandoff?.senderLabel == "hive", "cross-project agent message must keep non-subagent attribution")
        // scratch/general/_general collapse to standalone General & project-scoped title disambiguation
        precondition(CalmRailModel.canonicalProjectSlug("scratch", projects: []) == "" && CalmRailModel.canonicalProjectSlug("Scratch", projects: []) == "" && CalmRailModel.canonicalProjectSlug("_GENERAL", projects: []) == "", "scratch/general/_general must canonicalize to empty standalone slug")
        precondition(CalmRailModel.projectDisplayLabel(slug: "scratch", project: ProjectItem(slug: "scratch", title: "Scratch", path: "")) == "General" && CalmRailModel.projectLabel(for: "scratch", projects: []) == "General", "scratch must display as General, never scratch")
        let scratchProjs = CalmRailModel.buildProjects(tasks: [], projects: [ProjectItem(slug: "scratch", title: "Scratch", path: "", hasFolder: false)])
        precondition(!scratchProjs.contains(where: { $0.slug.lowercased() == "scratch" }), "buildProjects must not emit a bogus scratch project")
        let crossProjA = TaskItem(id: 39701, title: "Shared Name", status: "working", project: "proj-a", need: "", updated: 100, sessionTitle: "Shared Name", agentId: 701)
        let crossProjB = TaskItem(id: 39702, title: "Shared Name", status: "working", project: "proj-b", need: "", updated: 200, sessionTitle: "Shared Name", agentId: 702)
        let genericA = TaskItem(id: 39703, title: "", status: "idle", project: "", need: "", updated: 300, agentId: 703)
        let genericB = TaskItem(id: 39704, title: "", status: "idle", project: "", need: "", updated: 400, agentId: 704)
        let disBuilt = CalmRailModel.buildProjectAgents([crossProjA, crossProjB, genericA, genericB], projects: [])
        precondition(disBuilt.agents.first { $0.representative.id == 39701 }?.title == "Shared Name" && disBuilt.agents.first { $0.representative.id == 39702 }?.title == "Shared Name", "Same title in different projects must not disambiguate")
        precondition(disBuilt.agents.first { $0.representative.id == 39703 }?.title == "Agent session" && disBuilt.agents.first { $0.representative.id == 39704 }?.title == "Agent session", "Generic Agent session fallback must not disambiguate")
        let tfSuite = "hive-task-filter-\(UUID().uuidString)", tfDefaults = UserDefaults(suiteName: tfSuite)!; defer { tfDefaults.removePersistentDomain(forName: tfSuite) }
        precondition(CalmRailModel.savedTaskFilter(for: "proj:demo-app", defaults: tfDefaults) == "prompts" && CalmRailModel.savedTaskFilter(for: "proj:gen", defaultFilter: "done", defaults: tfDefaults) == "done")
        CalmRailModel.saveTaskFilter("in_progress", for: "proj:demo-app", defaults: tfDefaults)
        precondition(CalmRailModel.savedTaskFilter(for: "proj:demo-app", defaults: tfDefaults) == "in_progress" && CalmRailModel.savedTaskFilter(for: "sess:a1", defaults: tfDefaults) == "prompts")
        // Zoomable lightbox math + HTML <img> outcome parsing
        let lbFit = ImageLightboxMath.fitMetrics(nativeSize: CGSize(width: 700, height: 1400), viewport: CGSize(width: 1440, height: 900))
        precondition(lbFit.fitSize.height <= 900 * 0.88 + 1 && lbFit.nativeZoom > 1.7 && lbFit.maxZoom >= 6.0, "Tall multi-panel screenshot must compute readable 1:1 nativeZoom")
        let lbZoomed = ImageLightboxMath.zoomAt(zoom: 1.0, pan: .zero, nextZoom: lbFit.nativeZoom, cursor: CGPoint(x: 720, y: 200), viewport: CGSize(width: 1440, height: 900), fitSize: lbFit.fitSize, maxZoom: lbFit.maxZoom)
        precondition(lbZoomed.zoom == lbFit.nativeZoom && lbZoomed.pan.y > 0, "Clicking top panel must zoom into top region")
        let lbReset = ImageLightboxMath.zoomAt(zoom: lbZoomed.zoom, pan: lbZoomed.pan, nextZoom: 1.0, cursor: CGPoint(x: 720, y: 450), viewport: CGSize(width: 1440, height: 900), fitSize: lbFit.fitSize, maxZoom: lbFit.maxZoom)
        precondition(lbReset.zoom == 1.0 && lbReset.pan == .zero, "Resetting zoom to 1.0 must recenter pan to zero")
        let htmlImgBlocks = RichOutcomeParser.parse("Before:\n<img src=\"/api/files/9099\" alt=\"Dark QA panel\">\nAfter")
        precondition(htmlImgBlocks.contains(.image("Dark QA panel", "/api/files/9099")), "RichOutcomeParser must parse HTML <img> tags into clickable enlargable images")
        // In-app File Viewer target parsing & UnifiedMarkdownBuilder file:// + relative links
        let vmMd = FileViewerTarget.parse("file:///var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md#L10-L20")
        precondition(vmMd?.path == "/var/lib/hive/work/1891/enrichment/recommender-and-ontology/RECOMMENDER_DESIGN.md" && vmMd?.name == "RECOMMENDER_DESIGN.md" && vmMd?.kind == .markdown && vmMd?.anchor == "L10-L20" && vmMd?.isServerApiFile == false, "FileViewerTarget must parse VM file:// markdown URL with fragment")
        let hiveFile = FileViewerTarget.parse("hive://file?path=%2FUsers%2Fyou%2Fdemo-app%2FREADME.md")
        precondition(hiveFile?.path == "/Users/you/demo-app/README.md" && hiveFile?.kind == .markdown, "FileViewerTarget must parse hive://file?path=")
        let apiDoc = FileViewerTarget.parse("/api/files/42")
        precondition(apiDoc?.isServerApiFile == true && apiDoc?.path == "/api/files/42", "FileViewerTarget must parse /api/files/ targets")
        let relSql = FileViewerTarget.parse("0016_recommender_core.sql", baseDir: "/var/lib/hive/work/1891/enrichment")
        precondition(relSql?.path == "/var/lib/hive/work/1891/enrichment/0016_recommender_core.sql" && relSql?.kind == .code, "FileViewerTarget must resolve relative links against baseDir")
        precondition(FileViewerTarget.parse("https://example.com/a.md") == nil && FileViewerTarget.parse("hive://settings?tab=rules") == nil, "FileViewerTarget must not hijack http or hive settings links")
        let mdAttr = UnifiedMarkdownBuilder.build("Delivered [RECOMMENDER_DESIGN.md](file:///var/lib/hive/work/1891/RECOMMENDER_DESIGN.md) and [SQL](0016_recommender_core.sql)", baseDir: "/var/lib/hive/work/1891")
        var foundLinks: [String] = []
        mdAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: mdAttr.length)) { val, _, _ in
            if let u = val as? URL { foundLinks.append(u.absoluteString) }
        }
        precondition(foundLinks.contains("file:///var/lib/hive/work/1891/RECOMMENDER_DESIGN.md") && foundLinks.contains("file:///var/lib/hive/work/1891/0016_recommender_core.sql"), "UnifiedMarkdownBuilder must emit clickable file:// and relative links: \(foundLinks)")
        // Single lead per project, zero subagents on Agents list, owner tasks separated
        var leadTask = TaskItem(id: 901, title: "Lead work", status: "working", project: "demo-app", need: "", updated: 5000); leadTask.agentId = 50; leadTask.sessionTitle = "Demo App"
        var secErr = TaskItem(id: 902, title: "Failed launch_agent", status: "needs", project: "demo-app", need: "", updated: 6000); secErr.agentId = 51; secErr.needsIsError = true
        var explicitSub = TaskItem(id: 903, title: "Subagent", status: "working", project: "demo-app", need: "", updated: 7000); explicitSub.agentId = 52; explicitSub.parentTaskId = 901
        var ownerItem = TaskItem(id: 904, title: "Owner checklist", status: "open", project: "demo-app", need: "", updated: 8000); ownerItem.assignee = "owner"
        let demoProj = [ProjectItem(slug: "demo-app", title: "Demo App", path: "/Users/you/demo-app", leadAgentId: 50, leadTaskId: 901)]
        var extBreak = TaskItem(id: 905, title: "External breakdown", status: "done", project: "demo-app", need: "", updated: 9000); extBreak.agentId = 53; extBreak.mode = "external"
        let leadRes = CalmRailModel.buildProjectLead(slug: "demo-app", allTasks: [leadTask, secErr, explicitSub, ownerItem, extBreak], projects: demoProj)
        precondition(leadRes.leadAgent?.representative.id == 901 && leadRes.leadAgent?.tasks.map(\.id) == [905, 901], "Project lead must include healthy external project tasks alongside lead tasks")
        precondition(leadRes.secondarySubagents.contains(where: { $0.taskId == 902 }) && !leadRes.secondarySubagents.contains(where: { $0.taskId == 905 }), "Secondary errored agent folds into Subagents while healthy external task stays in Tasks")
        precondition(!CalmRailModel.isSecondaryProjectSubagent(extBreak, projects: demoProj), "Healthy external project task must not be hidden as secondary subagent")
        precondition(!(leadRes.leadAgent?.tasks.contains(where: { $0.id == 904 }) ?? true), "Owner tasks must be excluded from lead agent tasks")
        precondition(CalmRailModel.isSecondaryProjectSubagent(secErr, projects: demoProj) && !CalmRailModel.isSecondaryProjectSubagent(leadTask, projects: demoProj), "Secondary project subagent detector must hide non-lead project agents from Home/Agents")
        let genBuilt = CalmRailModel.buildProjectAgents([leadTask, explicitSub, ownerItem], projects: demoProj)
        precondition(genBuilt.agents.count == 1 && genBuilt.agents[0].tasks.map(\.id) == [901], "buildProjectAgents must never include subagents or owner tasks in Agents list")
        // Clicking a child_task subagent must inspect it inline without switching selectedChat or wiping parent subagents
        let subStore = IdeStore(defaults: defaults, startPolling: false)
        subStore.tasks = [leadTask, explicitSub]
        subStore.selectedChat = 901
        let childSub = SubagentItem(id: "task-903", kind: "child_task", name: "Explicit subagent", status: "working", prompt: "Do work", summary: "Running", activity: "Running", device: "VM", model: "gemini-4-neon", effort: "high", taskId: 903, updated: 7000, hasHistory: true)
        precondition(!IdeStore.shouldFetchLocalSubagent(childSub) && !IdeStore.shouldFetchLocalSubagent(SubagentItem(id: "agent-51", kind: "project_subagent", name: "Sec", status: "error", prompt: "", summary: "", activity: "", device: "", model: "", effort: "", taskId: 902, updated: 6000, hasHistory: true)) && IdeStore.shouldFetchLocalSubagent(SubagentItem(id: "uuid-abc", kind: "inner", name: "Inner", status: "working", prompt: "", summary: "", activity: "", device: "", model: "", effort: "", taskId: 0, updated: 5000, hasHistory: true)), "shouldFetchLocalSubagent must skip server-backed child_task/project_subagent IDs")
        subStore.openSubagentHistory(childSub, parentTaskId: 901)
        precondition(subStore.selectedChat == 901 && subStore.inspectedSubagent?.id == "task-903" && subStore.inspectedSubagentParentTaskId == 901 && !subStore.subagents.isEmpty, "openSubagentHistory for child_task must keep selectedChat on parent and preserve parent subagents list")
        // Mac UnifiedMarkdownBuilder renders inline & display LaTeX math with baselineOffset scripts & symbols without false-matching currency or code
        let mathMd = "Overshoots by **$10^{122}\\times$**, ($T^{\\text{vac}}_{\\mu\\nu}k^\\mu k^\\nu = 0$), $R\\Box^{-2}R$, $\\Lambda$, $w(z)\\neq -1$, $\\dot{G}/G$. Budget $15 to $30 and `$x^2$`."
        let mathAttr = UnifiedMarkdownBuilder.build(mathMd)
        let mathStr = mathAttr.string
        precondition(!mathStr.contains("\\times") && !mathStr.contains("\\Lambda") && !mathStr.contains("\\Box") && !mathStr.contains("\\dot") && !mathStr.contains("\\neq"), "Raw LaTeX commands must be rendered cleanly: \(mathStr)")
        precondition(mathStr.contains("10122×") && mathStr.contains("μν") && mathStr.contains("□") && mathStr.contains("Λ") && mathStr.contains("≠") && mathStr.contains("G\u{0307}/G"), "Math symbols & accents must appear: \(mathStr)")
        precondition(mathStr.contains("$15 to $30") && mathStr.contains("$x^2$"), "Currency and inline code must stay literal: \(mathStr)")
        var sawSup = false, sawSub = false
        mathAttr.enumerateAttribute(.baselineOffset, in: NSRange(location: 0, length: mathAttr.length)) { val, _, _ in
            if let n = val as? CGFloat { if n > 1 { sawSup = true }; if n < -1 { sawSub = true } }
        }
        precondition(sawSup && sawSub, "Superscripts and subscripts must carry non-zero baselineOffset")
        // Task-scoped composer auto-associates sent messages with that task and Logs renders clickable ↩ task chip
        let assocItem = TaskItem(id: 3220, title: "Merge split session agents", status: "done", project: "hive", need: "", updated: 9000)
        let assocRes = Composer.composeTaskAssociatedSend(composed: "Please remove Cmd+R", followUpIds: [], associatedTask: assocItem)
        precondition(assocRes.targetTaskId == 3220 && assocRes.followUpIds == [3220] && assocRes.text == "> Follow up on “Merge split session agents”\n\nPlease remove Cmd+R", "Task composer must auto-associate sent message: \(assocRes)")
        let logEnc = OwnerInlineMessageView.encodedFromLog(assocRes.text, taskId: 3220)
        precondition(logEnc.contains(ChatTextView.followUpStart) && Composer.extractFollowUpIds(logEnc) == [3220], "Logs owner bubble must render clickable FollowUpAttachment chip: \(logEnc)")
        precondition(crMeta1.title == "Ship release" && crMeta1.rightText == "Waiting" && crMeta1.isException && !crMeta1.rightText.contains("·") && crMeta2.rightText == "Hive" && !crMeta2.isException && crProjs.count == 2 && crProjs.first(where: { $0.slug == "hive-app" })?.waitingCount == 1 && crProjs.first(where: { $0.slug == "demo-app" })?.totalCount == 2 && crViews.first(where: { $0.id == "goals" })?.count == 1)
        // Waiting-for-owner (`needs`), `idle`, `waiting_on`, and owner tasks must NOT inflate project or agent activeCount
        let genIdle = TaskItem(id: 34221, title: "Idle General Agent", status: "idle", project: "", need: "", updated: 9100, agentId: 701)
        let genWait = TaskItem(id: 34222, title: "Waiting General Agent", status: "needs", project: "", need: "Reply", updated: 9200, agentId: 702)
        let genOwnerWait = TaskItem(id: 34223, title: "Draft article", status: "needs", project: "", need: "", updated: 9300, agentId: 702, assignee: "owner")
        let genBlocked = TaskItem(id: 34224, title: "Up next", status: "waiting_on", project: "", need: "", updated: 9250, agentId: 702)
        let genProjs = CalmRailModel.buildProjects(tasks: [genIdle, genWait, genOwnerWait, genBlocked], projects: [])
        precondition(genProjs.first(where: { $0.slug == "" })?.activeCount == 0 && genProjs.first(where: { $0.slug == "" })?.waitingCount == 1, "General waiting/idle/owner tasks must not inflate activeCount: \(genProjs)")
        let genAgents = CalmRailModel.buildProjectAgents([genIdle, genWait, genOwnerWait, genBlocked], projects: []).agents
        precondition(genAgents.allSatisfy { $0.activeCount == 0 } && genAgents.filter { $0.waitingCount > 0 }.count == 1, "Waiting/idle agent sessions must have activeCount == 0")
        // Settings non-contradictory update subtitle + Decision option anti-clutter + Unified Cursor-style inline diff
        precondition(IdeStore.settingsUpdateSubtitle(available: false, installing: false, needsRestart: false, detail: "Up to date").isEmpty)
        precondition(!IdeStore.settingsUpdateSubtitle(available: true, installing: false, needsRestart: false, detail: "Up to date").contains("Up to date"))
        precondition(IdeStore.settingsUpdateSubtitle(available: true, installing: true, needsRestart: false, detail: "Up to date") == "Installing update…")
        precondition(IdeStore.settingsUpdateSubtitle(available: false, installing: false, needsRestart: true, detail: "Up to date").contains("Restart"))
        precondition(ComposerDecisionCard.compactOptionDetail("Use local voice", label: "Use local voice").isEmpty)
        let essay = "First compact sentence explaining the trade-off cleanly without repeating the heading.\nSecond paragraph that should never bloat the decision card into a multi-line wall of text."
        let compactDetail = ComposerDecisionCard.compactOptionDetail(essay, label: "Option A")
        precondition(!compactDetail.isEmpty && !compactDetail.contains("\n") && compactDetail.count <= 112, "Decision option detail must clamp to 1 crisp line: \(compactDetail)")
        let unifiedRows = UnifiedInlineDiff.buildRows(fullContent: "let a = 1\nlet b = 2\nlet c = 3", unifiedDiff: "@@ -1,3 +1,3 @@\n let a = 1\n-let b = 99\n+let b = 2\n let c = 3")
        precondition(unifiedRows.rows.count == 4 && unifiedRows.added == 1 && unifiedRows.removed == 1 && unifiedRows.changeRowIds == [2], "UnifiedInlineDiff must merge full file context with inline +/- rows: \(unifiedRows)")
        let extractedSec = UnifiedInlineDiff.extractSection(from: "diff --git a/x.swift b/x.swift\n@@ -1 +1 @@\n-old\n+new\ndiff --git a/y.swift b/y.swift\n@@ -1 +1 @@\n-a\n+b", fileName: "y.swift", path: "y.swift")
        precondition(extractedSec.contains("+b") && !extractedSec.contains("+new"), "extractSection must isolate target file diff")
        // Mac UI Redesign: folder projects vs standalone sessions, Cloud vs Local defaultNodes, auto-linked .md/code files, and project-scoped FileViewerTarget
        let cloudProj = ProjectItem(slug: "cloud-research", title: "Cloud Research", path: "", vmPath: "/opt/cloud-research", defaultNodes: ["vm"])
        let macProj = ProjectItem(slug: "local-app", title: "Local App", path: "/Users/you/local-app", defaultNodes: ["mac"])
        let noFolderProj = ProjectItem(slug: "scratch-proj", title: "Scratch", path: "", hasFolder: false, vmPath: "", defaultNodes: [])
        precondition(cloudProj.hasFolder && macProj.hasFolder && !noFolderProj.hasFolder, "ProjectItem.hasFolder must default from path or vmPath")
        let tCloudIdle = TaskItem(id: 35011, title: "Idle cloud task", status: "done", project: "cloud-research", need: "", updated: 9500)
        let tMacIdle = TaskItem(id: 35012, title: "Idle mac task", status: "done", project: "local-app", need: "", updated: 9400, reviewedAt: 9500)
        let tSolo = TaskItem(id: 35013, title: "Quick standalone ask", status: "open", project: "", need: "", updated: 9600, agentId: 801)
        let tScratch = TaskItem(id: 35014, title: "No-folder project ask", status: "working", project: "scratch-proj", need: "", updated: 9700, agentId: 802)
        let rtProjCloud = CalmRailModel.sessionRuntimeStatus(for: tCloudIdle, tasks: [tCloudIdle], project: cloudProj, vmConnected: false)
        let rtProjMac = CalmRailModel.sessionRuntimeStatus(for: tMacIdle, tasks: [tMacIdle], project: macProj, vmConnected: true)
        precondition(rtProjCloud.isCloud && rtProjCloud.label == "Idle in Cloud" && !rtProjMac.isCloud && rtProjMac.label == "Idle on Mac", "sessionRuntimeStatus must reflect ProjectItem.defaultNodes Cloud vs Mac even when idle: \(rtProjCloud) | \(rtProjMac)")
        let folderProjs = CalmRailModel.buildFolderProjects(tasks: [tCloudIdle, tMacIdle, tSolo, tScratch], projects: [cloudProj, macProj, noFolderProj])
        let soloSessions = CalmRailModel.buildStandaloneSessions(tasks: [tCloudIdle, tMacIdle, tSolo, tScratch], projects: [cloudProj, macProj, noFolderProj])
        precondition(folderProjs.map(\.slug).sorted() == ["cloud-research", "local-app"] && soloSessions.count == 2, "Sidebar must separate folder-backed Projects from standalone Sessions: \(folderProjs.map(\.slug)) | \(soloSessions.map(\.title))")
        // Sidebar completed count shows unread done in green and total done quietly when read (never noisy active count)
        let cloudSum = folderProjs.first { $0.slug == "cloud-research" }!
        let macSum = folderProjs.first { $0.slug == "local-app" }!
        precondition(cloudSum.doneCount == 1 && cloudSum.unreadDoneCount == 1 && macSum.doneCount == 1 && macSum.unreadDoneCount == 0, "Project summaries must track doneCount and unreadDoneCount")
        // Sidebar rows show ONLY waiting count or unread count (never total done or volatile timestamps)
        let smUnread = CalmRailModel.sidebarCountMeta(waiting: 0, unreadDone: 1, done: 5, active: 8)
        let smRead = CalmRailModel.sidebarCountMeta(waiting: 0, unreadDone: 0, done: 5, active: 8, fallback: "2m")
        let smWait = CalmRailModel.sidebarCountMeta(waiting: 2, unreadDone: 1, done: 5, active: 8)
        precondition(smUnread.text == "1" && smUnread.isGood && smRead.text.isEmpty && !smRead.isGood && smWait.text == "2 waiting" && smWait.isAccent, "sidebarCountMeta must return waiting count, clean green unread count, or empty string")
        // Auto-link inline code spans and bare prose file paths while never false-matching URLs, emails, versions, or domains
        let autoMd = "Read `ARCHITECTURE_OVERVIEW.md`, `./verify_all.sh`, `cloud/server/hive/gates.rs:440`, and prose SYSTEM_DESIGN.md, AUDIT.md, Exp 20/AUDIT/README.md. Ignore https://example.com/test.md, a@b.com, v1.2.3, and example.com."
        let autoAttr = UnifiedMarkdownBuilder.build(autoMd, projectSlug: "cloud-research")
        var autoLinks: [String] = []
        autoAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: autoAttr.length)) { val, _, _ in
            if let u = val as? URL { autoLinks.append(u.absoluteString) }
        }
        precondition(autoLinks.contains { $0.contains("ARCHITECTURE_OVERVIEW.md") && $0.contains("project=cloud-research") }, "Inline code .md file must auto-link with project slug: \(autoLinks)")
        precondition(autoLinks.contains { $0.contains("verify_all.sh") && $0.contains("project=cloud-research") }, "Inline ./verify_all.sh must auto-link: \(autoLinks)")
        precondition(autoLinks.contains { $0.contains("cloud/server/hive/gates.rs") && $0.contains("#L440") }, "Inline code path:line must auto-link with line fragment: \(autoLinks)")
        precondition(autoLinks.contains { $0.contains("SYSTEM_DESIGN.md") } && autoLinks.contains { $0.contains("AUDIT.md") } && autoLinks.contains { $0.contains("Exp%2020/AUDIT/README.md") || $0.contains("Exp+20/AUDIT/README.md") }, "Bare prose filenames and Exp 20/AUDIT/README.md must auto-link: \(autoLinks)")
        precondition(!autoLinks.contains { $0.contains("example.com") || $0.contains("a@b") || $0.contains("v1.2.3") }, "Auto-linker must never false-match URLs, emails, version numbers, or web domains: \(autoLinks)")
        let parsedProjFile = FileViewerTarget.parse("hive://file?path=ARCHITECTURE_OVERVIEW.md&project=cloud-research")
        precondition(parsedProjFile?.path == "ARCHITECTURE_OVERVIEW.md" && parsedProjFile?.projectSlug == "cloud-research" && parsedProjFile?.kind == .markdown, "FileViewerTarget.parse must preserve projectSlug for VM/project-scoped files")
        precondition(ProjectBrowserController.normalizedURLString("localhost:3000") == "http://localhost:3000" && ProjectBrowserController.normalizedURLString("example.com/docs") == "https://example.com/docs", "ProjectBrowserController must normalize URLs cleanly")
        // Mac HiveIDE Perf & Virtualization: zero-regex IdeStore.summary, background parseDashboardState, server doneCount/unreadDoneCount propagation, and O(N) project focusTask/isCloud
        precondition(IdeStore.summary("{\"done\":true}") == "", "summary must suppress compact JSON")
        precondition(IdeStore.summary("{ \n\t \"a\": 1 }") == "", "summary must suppress whitespace-padded JSON")
        precondition(IdeStore.summary("prefix {{ \"nested\": 2 }}") == "", "summary must suppress nested-brace JSON")
        precondition(IdeStore.summary("[working] {\"done\":true}") == "", "summary must suppress JSON even with [working] prefix")
        precondition(IdeStore.summary("[working] Indexing repo") == "Indexing repo", "summary must strip [working] prefix")
        precondition(IdeStore.summary("[working]") == "[working]", "summary must keep bare [working] without trailing space")
        precondition(IdeStore.summary("{not json} café") == "{not json} café", "summary must preserve non-JSON braces and Unicode")
        let dashJSON = Data(#"{"projects":[{"slug":"perf-proj","title":"Perf Proj","path":"/tmp/perf","lead_agent_id":99,"default_nodes":["vm"],"done_count":142,"unread_done_count":3}],"tasks":[{"id":5001,"title":"Latest task","status":"done","project":"perf-proj","agent_id":99,"updated":10000,"reviewed_at":10000,"progress":"[working] Running checks","outcome":"{ \"done\": true }"}],"now":20000}"#.utf8)
        let parsedDash = IdeStore.parseDashboardState(data: dashJSON, prevTok: [5001: 4200])
        precondition(parsedDash?.projects?.first?.doneCount == 142 && parsedDash?.projects?.first?.unreadDoneCount == 3, "parseDashboardState must parse done_count and unread_done_count")
        precondition(parsedDash?.tasks?.first?.tokens == 4200 && parsedDash?.tasks?.first?.progress == "Running checks" && parsedDash?.tasks?.first?.outcome == "", "parseDashboardState must preserve prevTok and fast summary rules")
        let perfSums = CalmRailModel.buildProjects(tasks: parsedDash?.tasks ?? [], projects: parsedDash?.projects ?? [], vmConnected: true)
        let perfSum = perfSums.first { $0.slug == "perf-proj" }
        precondition(perfSum?.doneCount == 142 && perfSum?.unreadDoneCount == 3 && perfSum?.focusTask?.id == 5001 && perfSum?.isCloud == true, "buildProjects must propagate server doneCount/unreadDoneCount and precompute focusTask/isCloud: \(String(describing: perfSum))")
        // Sidebar vs Header isCloud parity for external Mac sessions whose focus task is mode == "checklist"
        let extStateJSON = Data(#"{"projects":[{"slug":"hive","title":"Hive","path":"/Users/you/hive","lead_agent_id":266,"default_nodes":[]}],"tasks":[{"id":6001,"title":"Root external Mac session","status":"done","project":"hive","agent_id":266,"agent_role":"external","agent_name":"antigravity:sess-mac","mode":"external","device":"Owner MacBook","session_is_external":true,"execution_target":"mac","updated":10000,"reviewed_at":10000},{"id":6002,"title":"Checklist working step","status":"working","project":"hive","agent_id":266,"mode":"checklist","device":"","session_is_external":true,"updated":11000}],"now":12000}"#.utf8)
        let extParsed = IdeStore.parseDashboardState(data: extStateJSON, prevTok: [:])
        precondition(extParsed?.tasks?.count == 2 && extParsed?.tasks?[0].executionTarget == "mac" && extParsed?.tasks?[1].sessionIsExternal == true && extParsed?.tasks?[1].isExternalSession == true, "parseDashboardState must parse session_is_external and execution_target")
        let extProjList = extParsed?.projects ?? [], extTaskList = extParsed?.tasks ?? []
        let extSide = CalmRailModel.buildProjects(tasks: extTaskList, projects: extProjList, vmConnected: true).first { $0.slug == "hive" }
        let extLead = CalmRailModel.buildProjectLead(slug: "hive", allTasks: extTaskList, projects: extProjList)
        let extHdr = CalmRailModel.sessionRuntimeStatus(for: extLead.leadAgent?.representative, tasks: extLead.leadAgent?.tasks ?? [], project: extProjList.first, vmConnected: true)
        precondition(extSide != nil && !extSide!.isCloud && !extHdr.isCloud && extHdr.location == "Mac" && extHdr.iconName == "laptopcomputer", "External Mac session with working checklist focus task must resolve to Mac/local on BOTH sidebar and header: side=\(String(describing: extSide?.isCloud)) hdr=\(extHdr)")
        // Even if checklist task lacks session_is_external, sibling external task in the same session must still prevent false Cloud fallback on BOTH sidebar and header.
        let ckNoFlag = TaskItem(id: 6003, title: "Checklist without flag", status: "working", project: "hive", need: "", updated: 12000, mode: "checklist", device: "", agentId: 266)
        let extSib = TaskItem(id: 6004, title: "External sibling", status: "done", project: "hive", need: "", updated: 11000, mode: "external", device: "This Mac", agentId: 266, agentRole: "external")
        let sideParity = CalmRailModel.buildProjects(tasks: [ckNoFlag, extSib], projects: extProjList, vmConnected: true).first { $0.slug == "hive" }
        let leadParity = CalmRailModel.buildProjectLead(slug: "hive", allTasks: [ckNoFlag, extSib], projects: extProjList)
        let hdrParity = CalmRailModel.sessionRuntimeStatus(for: leadParity.leadAgent?.representative, tasks: leadParity.leadAgent?.tasks ?? [], project: extProjList.first, vmConnected: true)
        precondition(sideParity?.isCloud == false && hdrParity.isCloud == false && hdrParity.location == "Mac", "Sidebar and header must never disagree when focus task is checklist on an external Mac session: side=\(String(describing: sideParity?.isCloud)) hdr=\(hdrParity)")
        let rtExpWin = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 6005, title: "Win", status: "working", project: "", need: "", updated: 1, executionTarget: "windows"), vmConnected: true)
        let rtExpVm = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 6006, title: "Transferred VM", status: "working", project: "hive", need: "", updated: 2, executionTarget: "vm"), tasks: [extSib], vmConnected: false)
        precondition(!rtExpWin.isCloud && rtExpWin.location == "Windows" && rtExpWin.iconName == "desktopcomputer" && rtExpVm.isCloud && rtExpVm.location == "Cloud" && rtExpVm.iconName == "cloud", "Explicit executionTarget must take precedence: \(rtExpWin) | \(rtExpVm)")
        // Unified project naming across sidebar, breadcrumb, and header: folder-backed projects use exact folder basename only
        precondition(CalmRailModel.canonicalProjectSlug("/Users/you/hive", projects: []) == "hive" && CalmRailModel.projectLabel(for: "/Users/you/hive", projects: []) == "hive", "Raw folder paths must display exact folder basename without title-casing")
        let foundryProj = ProjectItem(slug: "type-foundry", title: "Type Foundry", path: "/Users/you/type-foundry")
        let hiveProjItem = ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive")
        let nonFolderProj = ProjectItem(slug: "research", title: "Research Notes", path: "")
        precondition(CalmRailModel.projectDisplayLabel(slug: "type-foundry", project: foundryProj) == "type-foundry" && CalmRailModel.projectDisplayLabel(slug: "hive", project: hiveProjItem) == "hive" && CalmRailModel.projectDisplayLabel(slug: "research", project: nonFolderProj) == "Research Notes", "Folder-backed projects must always display exact folder basename only")
        let namedDivergent = TaskItem(id: 6101, title: "Fix auth edge case", status: "working", project: "demo-app", need: "", updated: 13000, sessionTitle: "Divergent Session Name", agentId: 50)
        let namedLead = CalmRailModel.buildProjectLead(slug: "demo-app", allTasks: [namedDivergent], projects: demoProj)
        let namedSide = CalmRailModel.buildProjects(tasks: [namedDivergent], projects: demoProj).first { $0.slug == "demo-app" }
        precondition(namedLead.label == "demo-app" && namedLead.leadAgent?.title == "demo-app" && namedSide?.label == "demo-app", "Folder-backed named projects must display exact folder basename consistently in sidebar, breadcrumb, and header")
        // One-click markAllDoneTasksRead clears unread done dots optimistically per project
        let mStore = IdeStore(defaults: defaults, startPolling: false); mStore.now = 20_000
        mStore.projects = [ProjectItem(slug: "demo-app", title: "Demo App", path: "/Users/you/demo-app", doneCount: 2, unreadDoneCount: 2)]
        mStore.tasks = [TaskItem(id: 6201, title: "Done 1", status: "done", project: "demo-app", need: "", updated: 15_000, reviewedAt: 0, unreadUpdates: 1), TaskItem(id: 6202, title: "Done 2", status: "done", project: "demo-app", need: "", updated: 16_000, reviewedAt: 0, unreadUpdates: 2), TaskItem(id: 6203, title: "Other done", status: "done", project: "other-proj", need: "", updated: 16_000, reviewedAt: 0, unreadUpdates: 1)]
        mStore.markPanelTaskReadImmediately(6201, persist: false, nowMs: 20_500)
        precondition(!IdeStore.isPanelTaskUnread(mStore.tasks[0]) && IdeStore.isPanelTaskUnread(mStore.tasks[1]) && mStore.projects[0].unreadDoneCount == 1, "markPanelTaskReadImmediately must decrement matching project unreadDoneCount immediately")
        mStore.recordOptimisticUnread(6201, nowMs: 20_600)
        precondition(IdeStore.isPanelTaskUnread(mStore.tasks[0]) && mStore.projects[0].unreadDoneCount == 2, "recordOptimisticUnread must increment matching project unreadDoneCount immediately")
        mStore.markAllDoneTasksRead(projectSlug: "demo-app", nowMs: 21_000)
        precondition(!IdeStore.isPanelTaskUnread(mStore.tasks[0]) && !IdeStore.isPanelTaskUnread(mStore.tasks[1]) && IdeStore.isPanelTaskUnread(mStore.tasks[2]) && mStore.projects[0].unreadDoneCount == 0, "markAllDoneTasksRead must clear all unread done tasks for the target project only")
        precondition(IdeStore.remoteCheckInterval <= 180, "Mac app must poll GitHub Releases frequently (<=180s)")
        // Collapsible right-panel Files folder tree
        let treeEntries = [ProjectFileEntry(path: "README.md", size: 120), ProjectFileEntry(path: "src/ui/App.swift", size: 800), ProjectFileEntry(path: "src/core.swift", size: 400), ProjectFileEntry(path: "docs/guide.md", size: 300)]
        let fileTree = ProjectFileTreeBuilder.buildTree(from: treeEntries)
        precondition(fileTree.count == 3 && fileTree[0].isFolder && fileTree[0].name == "docs" && fileTree[1].isFolder && fileTree[1].name == "src" && fileTree[1].fileCount == 2 && !fileTree[2].isFolder && fileTree[2].name == "README.md", "File tree must group nested folders and sort folders before files: \(fileTree.map(\.name))")
        let collapsedRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: [], forceExpandAll: false)
        let expandedSrcRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: ["src"], forceExpandAll: false)
        let filteredAllRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: [], forceExpandAll: true)
        precondition(collapsedRows.count == 3 && expandedSrcRows.count == 5 && filteredAllRows.count == 7, "Folder tree flatten must respect expand/collapse and auto-expand matching branches when filtering: \(collapsedRows.count) / \(expandedSrcRows.count) / \(filteredAllRows.count)")
        // Hive v2 Wave-2: Antigravity single empty New Tab + in-place replace, PromptTimeline/Trace parsing, FileTypeIcon, 1:1 subagent target_task_ids parity, & honest Task Detail status
        let v2Store = IdeStore(defaults: defaults, startPolling: false); v2Store.setRightPanelScope("proj:demo-vid")
        precondition(v2Store.rightPanelTabs.count == 1 && v2Store.rightPanelTabs[0].kind == .empty && v2Store.rightPanelTabs[0].title == "New Tab", "Default right panel must open with one empty New Tab")
        let extraEmpty = v2Store.openEmptyTab(projectSlug: "demo-vid"); let termRep = v2Store.replaceRightPanelTab(id: extraEmpty.id, with: RightPanelTabItem(id: "terminal:1", kind: .terminal, title: "Terminal", projectSlug: "demo-vid"))
        precondition(termRep.kind == .terminal && v2Store.rightPanelTabs.contains { $0.id == "terminal:1" } && !v2Store.rightPanelTabs.contains { $0.id == extraEmpty.id }, "replaceRightPanelTab must convert empty tab in-place")
        let bopTab = v2Store.openFileTab(path: "/api/files/demo-clip-v3.4.mp4", projectSlug: "demo-vid"), brTab = v2Store.openBrowserTab(url: "https://example.com/a", projectSlug: "demo-vid"), subTab = v2Store.openSubagentTab(subId: "task:4401", title: "Render worker", taskId: 4401, projectSlug: "demo-vid")
        precondition(bopTab != nil && v2Store.rightPanelTabs.contains { $0.kind == .file && $0.title == "demo-clip-v3.4.mp4" } && v2Store.rightPanelTabs.contains { $0.id == brTab.id && $0.url == "https://example.com/a" } && v2Store.rightPanelTabs.contains { $0.id == subTab.id && $0.subId == "task:4401" })
        v2Store.setRightPanelScope("proj:hive"); precondition(v2Store.rightPanelFileModel.target == nil && !v2Store.rightPanelOpen && !v2Store.rightPanelTabs.contains { $0.title == "demo-clip-v3.4.mp4" || $0.subId == "task:4401" }, "Project switch must isolate tabs, subagents, and rightPanelOpen")
        v2Store.setRightPanelScope("proj:demo-vid"); precondition(v2Store.rightPanelOpen && v2Store.rightPanelTabs.contains { $0.title == "demo-clip-v3.4.mp4" } && v2Store.rightPanelTabs.contains { $0.subId == "task:4401" }); v2Store.closeRightPanelTab(id: bopTab!.id); precondition(!v2Store.rightPanelTabs.contains { $0.id == bopTab!.id })
        precondition(!CalmRailModel.showsRightPanel(for: .home, overlayTaskId: nil) && !CalmRailModel.showsRightPanel(for: .addons, overlayTaskId: nil) && CalmRailModel.showsRightPanel(for: .project("hive"), overlayTaskId: nil), "Home/Add-ons must hide right sidebar")
        precondition(PromptTimelineItem.dedupeClarificationText("Clarification selected:\n- Scope: Prod\n\nScope: Prod") == "Clarification selected:\n- Scope: Prod" && ProjectFileTreeBuilder.buildTree(from: [ProjectFileEntry(path: "src/a.swift", gitStatus: "modified", added: 3, removed: 1)]).first?.changedCount == 1)
        let tlParsed = PromptTimelineData.parse(["project": "hive", "has_more": true, "next_before_at": 1000, "prompts": [["id": 1, "at": 2000, "text": "Fix UI", "who": "owner", "tasks": [["id": 42, "title": "Ship timeline", "status": "working", "unread": false, "active_subagent_id": "task:99"]], "trace_summary": ["steps": 3, "subagents": 1, "thinking": 1, "has_trace": true]], ["id": 2, "at": 3000, "text": "Ready", "who": "handoff", "sender_name": "design-font", "sender_project": "design-font", "sender_task_id": 77]]])
        let trParsed = PromptTraceData.parse(["thinking": ["Inspecting SwiftUI files"], "steps": [["id": "s1", "tool": "edit_file", "path": "automation/desktop/mac/Models.swift", "status": "done", "duration_ms": 18]], "subagents": [["id": "task:99", "name": "UI Worker", "status": "working", "target_task_ids": [42]]]])
        precondition(tlParsed.hasMore && tlParsed.prompts.count == 2 && tlParsed.prompts[1].isHandoff && tlParsed.prompts[1].senderProject == "design-font" && tlParsed.prompts[0].traceSummary.label(isLive: true) == "Live trace (3 steps, 1 subagent)" && trParsed.thinking == ["Inspecting SwiftUI files"] && trParsed.steps.first?.filePath == "automation/desktop/mac/Models.swift" && trParsed.subagents.first?.targetTaskIds == [42])
        precondition(FileTypeIcon.spec(for: "a.rs").label == "RS" && FileTypeIcon.spec(for: "a.swift").symbol == "swift" && FileTypeIcon.spec(for: "a.svelte").label == "SV" && FileTypeIcon.spec(for: "a.ts").label == "TS" && FileTypeIcon.spec(for: "a.png").symbol == "photo")
        let sub4581 = SubagentItem(["id": "task:4589", "name": "Parity Worker", "status": "working", "task_id": 4589, "activity": "Running tests", "target_task_ids": [4581]])
        let ck4581 = TaskItem(id: 4581, title: "Target checklist", status: "waiting_on", project: "hive", need: "", updated: 500, mode: "checklist"), root4581 = TaskItem(id: 4580, title: "Root lead", status: "working", project: "hive", need: "", updated: 600, mode: "worker"), blocked4582 = TaskItem(id: 4582, title: "Blocked task", status: "waiting_on", project: "hive", need: "", updated: 400, mode: "checklist", dependsOn: [9999])
        precondition(CalmRailModel.isSubagentBackedWorking(ck4581, allTasks: [root4581, ck4581], subagents: [sub4581]) && CalmRailModel.filterVisibleSessionTasks([root4581, ck4581], allTasks: [root4581, ck4581], subagents: [sub4581]).map(\.id) == [4581] && CalmRailModel.buildProjects(tasks: [root4581, ck4581], projects: [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive")], subagents: [sub4581]).first?.activeCount == 1)
        let detWithSub = TaskOutcomeDetail(id: 4582, title: "Blocked task", status: "waiting_on", quote: "", outcome: "", outcomeHtml: "", outcomeDiff: "", why: "", need: "", updated: 500, reviewedAt: 0, activeSubagent: sub4581)
        precondition(TaskOutcomeWorkspaceView.resolvedStatusLabel(for: ck4581, detail: nil, allTasks: [ck4581], subagents: [sub4581]) == "In progress" && TaskOutcomeWorkspaceView.resolvedStatusLabel(for: blocked4582, detail: detWithSub) == "In progress" && TaskOutcomeWorkspaceView.resolvedStatusLabel(for: blocked4582, detail: nil) == "Up next")
        // Owner screenshot Files fixes: exclude non-repo /api/files + /var/lib/hive + /tmp from tree, compact single-child folder chains, harvest newest-first subagent deliverables
        let dirtyTree = ProjectFileTreeBuilder.buildTree(from: [ProjectFileEntry(path: "/api/files/demo-clip-v3.4.mp4"), ProjectFileEntry(path: "/var/lib/hive/work/4407/v34/vocals/take1.wav"), ProjectFileEntry(path: "/tmp/scratch.txt"), ProjectFileEntry(path: "a/b/c/leaf.swift")])
        precondition(dirtyTree.count == 1 && dirtyTree[0].isFolder && dirtyTree[0].name == "a/b/c" && dirtyTree[0].children.map(\.name) == ["leaf.swift"], "Project files tree must exclude /api/files, /var/lib/hive, /tmp and compact single-child folder chains: \(dirtyTree)")
        let olderDeliv = TaskItem(id: 4401, title: "Render v3.4", status: "done", project: "demo-vid", need: "", updated: 1000, outcome: "Saved [demo](/api/files/demo-clip-v3.4.mp4) and /var/lib/hive/work/4407/demo-clip-v3.4.mp4")
        let newerSubDeliv = TaskItem(id: 4402, title: "Render v3.5", status: "done", project: "demo-vid", need: "", updated: 5000, outcome: "Rendered [v3.5](/api/files/demo-clip-v3.5.mp4)", parentTaskId: 4401)
        let mentionedDelivs = ProjectFileTreeBuilder.collectMentionedFiles(sessionTasks: [olderDeliv], allTasks: [olderDeliv, newerSubDeliv], subagents: [], taskOutcomes: [:], projectSlug: "demo-vid", projects: [])
        precondition(mentionedDelivs.map(\.name) == ["demo-clip-v3.5.mp4", "demo-clip-v3.4.mp4"] && mentionedDelivs[1].path == "/api/files/demo-clip-v3.4.mp4", "Mentioned in session must surface newest subagent deliverables first and dedup by basename preferring /api/files: \(mentionedDelivs.map(\.path))")
        // Honest server online flag, flat node engine, integer agents[i].tokens, and array depends_on_ids
        let nodeJSON = Data(#"{"agents":[{"id":88,"kind":"codex","model":"gpt-5","effort":"high","tokens":6000}],"tasks":[{"id":4551,"title":"Dep task","status":"waiting_on","agent_id":88,"depends_on_ids":[10,12],"updated":60000}],"nodes":[{"id":"iphone-1","name":"Owner iPhone","kind":"ios","seen":1000,"online":false},{"id":"mac-1","name":"Owner MacBook","kind":"mac","seen":1000,"engine":"antigravity","online":true},{"id":"legacy-1","name":"Legacy Node","kind":"linux","seen":50000}],"now":60000}"#.utf8)
        let parsedClean = IdeStore.parseDashboardState(data: nodeJSON, prevTok: [:])!, parsedNodes = parsedClean.nodes!
        precondition(parsedNodes.count == 3 && !parsedNodes[0].isOnline(now: 1500) && parsedNodes[1].isOnline(now: 999_999) && parsedNodes[1].engine == "antigravity" && parsedNodes[2].isOnline(now: 60000) && !parsedNodes[2].isOnline(now: 200_000), "NodeItem must read flat engine and online flag cleanly")
        precondition(parsedClean.tasks?.first?.tokens == 6000 && parsedClean.tasks?.first?.dependsOn == [10, 12], "parseDashboardState must read agents[i].tokens and depends_on_ids directly")
        // PromptTimeline v2: followup_task_id, replies, attachment normalization, [Image N:] stripping, & 0ms optimistic lifecycle
        let tlV2 = PromptTimelineData.parse(["project": "hive", "prompts": [["id": "req:7", "at": 4000, "text": "> Follow up on “Ship v2”\n\nCheck screenshot\n\n[Image 1: shot.png]\nAttachment: /var/lib/hive/files/7-shot.png", "who": "owner", "followup_task_id": 55, "followup_task_title": "Ship v2", "replies": [["id": "r1", "at": 4100, "text": "Done ![shot](/var/lib/hive/files/8-reply.png)"]], "attachments": [["path": "/var/lib/hive/files/7-shot.png", "name": "shot.png"]]]]])
        let tlCleaned = PromptTimelineItem.cleanContent(tlV2.prompts[0].text, existingAttachments: tlV2.prompts[0].attachments)
        let repCleaned = PromptTimelineItem.cleanContent(tlV2.prompts[0].replies[0].text, extractFollowup: false)
        precondition(tlV2.prompts[0].followupTaskId == 55 && tlV2.prompts[0].replies.count == 1 && tlCleaned.text == "Check screenshot" && tlCleaned.attachments.map(\.path) == ["/api/files/7-shot.png"] && repCleaned.text == "Done" && repCleaned.attachments.map(\.path) == ["/api/files/8-reply.png"], "PromptTimeline v2 cleaning/normalization failed")
        let tlStore = PromptTimelineStore.shared
        tlStore.appendOptimistic(clientMsgId: "cm-test-1", projectSlug: "hive", taskId: nil, text: "Optimistic prompt", attachmentPaths: ["/tmp/local.png"])
        precondition(tlStore.optimisticPrompts(forScope: "proj:hive").count == 1 && tlStore.optimisticPrompts(forScope: "proj:hive")[0].isOptimistic)
        tlStore.reconcileOptimistic(scope: "proj:hive", serverPrompts: [PromptTimelineItem(id: "req:99", at: Int64(Date().timeIntervalSince1970 * 1000) + 10, text: "Optimistic prompt", who: "owner", senderName: "", senderProject: "", senderTaskId: 0, attachments: [], tasks: [], traceSummary: .empty)])
        precondition(tlStore.optimisticPrompts(forScope: "proj:hive").isEmpty, "reconcileOptimistic must clear matched optimistic item")
        tlStore.appendOptimistic(clientMsgId: "cm-test-2", projectSlug: "hive", taskId: nil, text: "Failed prompt")
        tlStore.removeOptimistic(clientMsgId: "cm-test-2")
        precondition(tlStore.optimisticPrompts(forScope: "proj:hive").isEmpty, "removeOptimistic must clear failed optimistic item")
        // 5-fix checks: 1:1 subagent claim, edit diff synthesis/stats, & FileTypeIcon vector logo coverage
        let sharedSub = SubagentItem(["id": "task:500", "name": "Worker", "status": "working", "task_id": 500, "target_task_ids": [501, 502]])
        let t501 = TaskItem(id: 501, title: "Task A", status: "waiting_on", project: "hive", need: "", updated: 100, mode: "checklist"), t502 = TaskItem(id: 502, title: "Task B", status: "waiting_on", project: "hive", need: "", updated: 100, mode: "checklist")
        precondition(CalmRailModel.isSubagentBackedWorking(t501, allTasks: [t501, t502], subagents: [sharedSub]) && !CalmRailModel.isSubagentBackedWorking(t502, allTasks: [t501, t502], subagents: [sharedSub]), "1 running subagent must back at most 1 In progress task")
        let editStep = PromptTraceStep.parse(["id": "e1", "tool": "edit_file", "arguments": ["Path": "app.py", "Target": "old1", "Replacement": "new1\nnew2"]], idx: 0)
        precondition(editStep.kind == "edit" && editStep.added == 2 && editStep.removed == 1 && editStep.diff.contains("+new2") && editStep.diff.contains("-old1"), "Edit trace step must synthesize diff & counts: \(editStep)")
        let stepParsed = ChatEntry.fromStepRow(id: 1, who: "tool", text: "{\"tool\":\"edit_file\",\"arguments\":{\"Path\":\"main.swift\",\"Target\":\"a\",\"Replacement\":\"b\\nc\"}}")?.entry; precondition(stepParsed?.stepKind == "edit" && stepParsed?.stepAdded == 2 && stepParsed?.stepRemoved == 1 && stepParsed?.stepDiff.contains("+c") == true, "ChatEntry.fromStepRow must extract stepDiff & counts")
        let bdRows: [[String: Any]] = [["id": 1, "who": "tool-item", "text": "{\"id\":\"c1\",\"tool\":\"edit_file\",\"status\":\"inProgress\",\"arguments\":{\"Path\":\"output/build_demo.py\",\"Target\":\"ctx\\nold1\\nold2\",\"Replacement\":\"ctx\\nnew1\\nnew2\\nnew3\"}}"], ["id": 2, "who": "tool-item", "text": "{\"id\":\"c1\",\"tool\":\"edit_file\",\"status\":\"completed\",\"added\":0,\"removed\":0,\"arguments\":{\"Path\":\"output/build_demo.py\"}}"], ["id": 3, "who": "tool", "text": "{\"tool\":\"edit_file\",\"arguments\":{\"Path\":\"output/build_demo.py\",\"Edits\":[{\"Target\":\"a\",\"Replacement\":\"b\\nc\"},{\"Target\":\"x\\ny\",\"Replacement\":\"z\"}]}}"], ["id": 4, "who": "tool-item", "text": "{\"tool\":\"write_file\",\"arguments\":{\"Path\":\"output/new.py\",\"Content\":\"l1\\nl2\\nl3\\nl4\\n\"}}"], ["id": 5, "who": "files", "text": "{\"path\":\"output/build_demo.py\",\"diff\":\"@@ -1 +1,2 @@\\n-old\\n+n1\\n+n2\\n\"}"], ["id": 6, "who": "tool", "text": "{\"tool\":\"apply_patch\",\"arguments\":{\"input\":\"*** Begin Patch\\n*** Update File: output/build_demo.py\\n@@\\n-o1\\n+n1\\n+n2\\n*** End Patch\"}}"], ["id": 7, "who": "files", "text": "{\"path\":\"output/build_demo.py\",\"added\":0,\"removed\":0,\"output\":\"Made 1 replacement in output/build_demo.py (+14/-3 lines).\"}"]]
        let bdParsed = IdeStore.entries(bdRows, inTask: true); precondition(bdParsed.count == 6 && bdParsed[0].text == "Edited output/build_demo.py" && bdParsed[0].stepAdded == 3 && bdParsed[0].stepRemoved == 2 && bdParsed[0].stepDiff.contains("+new3") && bdParsed[1].stepAdded == 3 && bdParsed[1].stepRemoved == 3 && bdParsed[2].stepAdded == 4 && bdParsed[2].stepRemoved == 0 && bdParsed[3].stepAdded == 2 && bdParsed[3].stepRemoved == 1 && bdParsed[4].stepAdded == 2 && bdParsed[4].stepRemoved == 1 && bdParsed[4].stepInput == "output/build_demo.py" && bdParsed[5].stepAdded == 14 && bdParsed[5].stepRemoved == 3 && TraceCraftHelpers.summarizeStepGroup(bdParsed).contains("(+28 -10)") && TraceCraftHelpers.stepFilePath(for: bdParsed[0]) == "output/build_demo.py", "Subagent edit rows must extract & preserve +added/-removed and inline diff: \(bdParsed.map { ($0.text, $0.stepAdded, $0.stepRemoved) })")
        let pyHighlighted = SyntaxHighlighter.highlightLine("def run(x): # ok", ext: "py")
        precondition(pyHighlighted.runs.contains { $0.foregroundColor == Color(hex: 0xC4A7F7) } && pyHighlighted.runs.contains { $0.foregroundColor == Ink.faint }, "SyntaxHighlighter must highlight Python keywords and comments")
        precondition(SubagentHistoryBody.cleanTranscriptText("The following is a <SYSTEM_MESSAGE>...\n• R12 rule\n<USER_REQUEST>Real task</USER_REQUEST>", who: "owner") == "Real task" && SubagentHistoryBody.compactFailoverNote("Auto-switched provider from codex to Antigravity (gemini-4-neon). Upgrade to Plus...") == "Switched to Antigravity (gemini-4-neon)", "SubagentHistoryBody must strip system/rules and collapse failover notes")
        // universal Task Outcome selection & commenting (outcome_html WKWebView bridge, image refs, selectable diffs)
        let imgRef = WorkspaceElementRef(label: "Rules screenshot", selector: "img", tag: "img", text: "Rules screenshot", frameHref: "/api/files/18353.png", cropPath: "")
        precondition(imgRef.markdownQuote == "> [Selected image: `Rules screenshot` (/api/files/18353.png)]", "Image WorkspaceElementRef must serialize cleanly with source: \(imgRef.markdownQuote)")
        precondition(TaskDashboard.outcomeSelectionScript.contains("hiveOutcomeSelect") && TaskDashboard.outcomeSelectionScript.contains("selectionchange") && TaskDashboard.pointScript.contains("el.currentSrc"), "TaskDashboard must bridge text selection and image/element picking from outcome_html")
        let _ = SelectableDiffTextView(lines: ["@@ -1 +1 @@", "-old", "+new"], onQuote: { _ in })
        // Defensive deduplication of Earlier updates + Per-file scannable diff parsing/collapse
        let fileIdDupRevs = TaskOutcomeRevision.parseList([
            ["id": 601, "rev": 1, "at": Int64(100), "status": "done", "outcome": "Rendered [shot](/api/files/18874/shot.png) and verified fix at abc1234 [R12].", "is_current": false],
            ["id": 0, "rev": 2, "at": Int64(200), "status": "done", "outcome": "Rendered [shot](/api/files/18877/shot.png) and verified fix at def5678 [R13].", "is_current": true]
        ])
        let dedupFileId = TaskOutcomeRevision.deduplicateHistory(fileIdDupRevs)
        precondition(dedupFileId.count == 1 && dedupFileId[0].rev == 1 && dedupFileId[0].outcome.contains("18877"), "must suppress file-ID/SHA/rule-only duplicate revision")
        let nearDupRevs = TaskOutcomeRevision.parseList([
            ["id": 701, "rev": 1, "at": Int64(100), "status": "done", "outcome": "Initial draft summary of completely separate billing migration", "outcome_html": "<div>billing</div>", "is_current": false],
            ["id": 702, "rev": 2, "at": Int64(200), "status": "done", "outcome": "Fixed header alignment and spacing across sidebar prompt rows", "is_current": false],
            ["id": 0, "rev": 3, "at": Int64(300), "status": "done", "outcome": "Fixed the header alignment and spacing cleanly across all sidebar prompt rows", "is_current": true]
        ])
        let dedupNear = TaskOutcomeRevision.deduplicateHistory(nearDupRevs)
        let dedupResolved = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: nearDupRevs, pinnedRev: nil, showAll: false)
        precondition(dedupNear.count == 2 && dedupNear.map(\.rev) == [1, 2] && dedupNear[0].id == 701 && dedupNear[1].id == 0 && dedupResolved.history.count == 2, "must suppress near-duplicate rewordings while keeping distinct revisions and renumbering")
        let multiFileDiff = "diff --git a/a.swift b/a.swift\nindex 111..222 100644\n--- a/a.swift\n+++ b/a.swift\n@@ -1 +1,2 @@\n-oldA\n+newA1\n+newA2\n@@ -20 +20 @@\n ctx\ndiff --git a/b.py b/b.py\n@@ -1,2 +1 @@\n-oldB1\n-oldB2\n+newB\ndiff --git a/c.ts b/c.ts\n@@ -1 +1 @@\n-oldC\n+newC\ndiff --git a/d.rs b/d.rs\n@@ -1 +1 @@\n-oldD\n+newD"
        let multiDiffSecs = DiffParser.split(multiFileDiff), diffStats = DiffOutcomeView.summaryStats(for: multiDiffSecs), defClosed = DiffOutcomeView.defaultCollapsedIds(for: multiDiffSecs)
        precondition(!DiffOutcomeView.defaultChangesExpanded && multiDiffSecs.count == 4 && diffStats.files == 4 && diffStats.added == 5 && diffStats.removed == 5 && defClosed == Set([0, 1, 2, 3]) && multiDiffSecs[0].lines == ["-oldA", "+newA1", "+newA2", "⋯", " ctx"], "must collapse Changes & per-file diffs by default, strip git plumbing headers, replace 2nd+ hunks with ⋯, and keep accurate stats")
        // Mac declutter, clean inline file links, duration suppression, and owner inline prompt rendering
        precondition(CalmRailTaskRowView.restingDisplayLabel(right: "8h", glyph: .readDone) == "8h" && CalmRailTaskRowView.restingDisplayLabel(right: "", glyph: .running) == "Running" && CalmRailTaskRowView.restingDisplayLabel(right: "Waiting", glyph: .waiting) == "Waiting", "resting row must show single timestamp or semantic label")
        precondition(TaskOutcomeWorkspaceView.cleanDisplayDuration("Took 0s") == "" && TaskOutcomeWorkspaceView.cleanDisplayDuration("Took 4s") == "" && TaskOutcomeWorkspaceView.cleanDisplayDuration("2s") == "" && TaskOutcomeWorkspaceView.cleanDisplayDuration("1s / ~15m") == "~15m" && TaskOutcomeWorkspaceView.cleanDisplayDuration("Took 5s") == "Took 5s" && TaskOutcomeWorkspaceView.cleanDisplayDuration("4m / ~22m") == "4m / ~22m", "must suppress sub-5s duration noise")
        let ownerRaw = PromptTimelineItem.ownerInlineRaw(text: "> Follow up on “Ship v2”\nCheck this\n[Image 1: shot.png]\nAttachment: /var/lib/hive/files/7-shot.png", attachments: [PromptTimelineAttachment(id: "0", name: "shot.png", path: "/api/files/7-shot.png")], followupTaskId: 55, followupTitle: "Ship v2")
        let ownerEnc = OwnerInlineMessageView.encodedFromLog(ownerRaw, taskId: 55)
        precondition(ownerEnc.contains(ChatTextView.followUpStart) && ownerEnc.contains("\(ChatTextView.imgStart)/api/files/7-shot.png\(ChatTextView.imgEnd)"), "PromptTimeline owner message must preserve inline follow-up and Image 1 chips: \(ownerEnc)")
        let linkAttr = UnifiedMarkdownBuilder.build("See [Foo.swift](Foo.swift) and `Bar.rs` and SYSTEM_DESIGN.md", baseDir: "/tmp", projectSlug: "hive"); var linkTints = 0, linkUnderlines = 0; linkAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: linkAttr.length)) { val, r, _ in guard val != nil else { return }; if linkAttr.attribute(.backgroundColor, at: r.location, effectiveRange: nil) != nil { linkTints += 1 }; if linkAttr.attribute(.underlineStyle, at: r.location, effectiveRange: nil) != nil { linkUnderlines += 1 } }; precondition(linkTints == 3 && linkUnderlines == 0, "inline file links must use subtle tint without underline clutter: tints=\(linkTints) underlines=\(linkUnderlines)")
        let ruleAttr = UnifiedMarkdownBuilder.build("Follow R42, (R42 / R99), [R42], `R88`, https://example.com/R42, foo/R42.png, and R42-foo", baseDir: "/tmp", projectSlug: "hive"); var ruleHrefs: [String] = []; ruleAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: ruleAttr.length)) { val, _, _ in if let u = (val as? URL)?.absoluteString { ruleHrefs.append(u) } }
        let parsedRuleBlocks = RichOutcomeParser.parse("Verified [R42] and [M7].")
        precondition(ruleHrefs.filter { $0.hasPrefix("hive://rule/") } == ["hive://rule/42", "hive://rule/42", "hive://rule/99", "hive://rule/42", "hive://rule/88"] && !ruleHrefs.contains("hive://rule/0") && parsedRuleBlocks == [.document("Verified [R42] and.")], "Rule citation auto-linking or [R#] preservation failed: \(ruleHrefs) \(parsedRuleBlocks)")
        let ruleStore = IdeStore(defaults: defaults, startPolling: false); ruleStore.openHiveTarget("hive://rule/42"); precondition(ruleStore.page == .devices && ruleStore.settingsTab == "rules" && ruleStore.settingsOverlay == .rules && ruleStore.kbFocusTarget == "r:42", "openHiveTarget hive://rule/42 must focus exact rule")
        ruleStore.openHiveTarget("hive://knowledge?tab=rules"); precondition(ruleStore.kbFocusTarget.isEmpty && ruleStore.settingsOverlay == .rules, "openHiveTarget bare rules must clear kbFocusTarget")
        // Mac outcome prefetch selection/dedup and empty stalled needs subagent classification
        let pf1 = TaskItem(id: 47441, title: "Unread", status: "done", project: "hive", need: "", updated: 500, agentId: 77, reviewedAt: 0); var pf2 = TaskItem(id: 47442, title: "Complete", status: "done", project: "hive", need: "", updated: 900, agentId: 77, reviewedAt: 0); pf2.outcomeComplete = true; let pf3 = TaskItem(id: 47443, title: "Read", status: "done", project: "hive", need: "", updated: 800, agentId: 77, reviewedAt: 800); let pf4 = TaskItem(id: 47444, title: "Unread older", status: "done", project: "hive", need: "", updated: 400, agentId: 77, reviewedAt: 0)
        precondition(CalmRailModel.topPrefetchTaskIds(from: [pf3, pf2, pf4, pf1], limit: 8) == [47441, 47444, 47443] && CalmRailModel.adjacentPrefetchTaskIds(around: 47443, allTasks: [pf1, pf2, pf3, pf4], projects: []).contains(47441), "must prioritize unread before read, skip outcomeComplete, and collect adjacent tasks")
        let stalledEmpty = IdeStore.sanitizedSubagent(SubagentItem(["id": "agent-99", "name": "Hive CI & Releases", "status": "needs", "task_id": 9999, "why": "", "need": "", "human_required": false])); precondition(!stalledEmpty.isOwnerWaiting && stalledEmpty.needsKind == "paused", "empty stalled worker must not classify as Waiting on you")
        // actionable owner tasks + 1:1 In progress == active subagent parity cap
        let ownAct = TaskItem(id: 47841, title: "Record demo", status: "open", project: "demo", need: "", updated: 900, assignee: "owner"); let ownDone = TaskItem(id: 47842, title: "Done owner", status: "done", project: "demo", need: "", updated: 800, assignee: "owner"); let demoProjs = [ProjectItem(slug: "demo", title: "demo", path: "/tmp/demo", leadAgentId: 88)]; let demoTasks = [TaskItem(id: 47840, title: "Lead", status: "idle", project: "demo", need: "", updated: 500, agentId: 88), ownAct, ownDone]
        let demoSum = CalmRailModel.buildProjects(tasks: demoTasks, projects: demoProjs).first
        precondition(demoSum?.waitingCount == 0 && IdeStore.totalOwnerWaitingBadgeCount(tasks: [ownAct, ownDone], approvalsCount: 0) == 0, "Personal assignee=owner tasks must not inflate sidebar waiting or dock badge")
        let work5 = (1...5).map { TaskItem(id: 47870 + $0, title: "W\($0)", status: "working", project: "hive", need: "", updated: Int64(100 + $0), mode: "checklist", agentId: 91) }; let subs2 = [SubagentItem(["id": "s1", "name": "S1", "status": "working", "task_id": 9001]), SubagentItem(["id": "s2", "name": "S2", "status": "working", "task_id": 9002])]
        precondition(CalmRailModel.inProgressTaskIds(from: work5, allTasks: work5, subagents: subs2, projects: []).count == 2, "In progress must cap 1:1 to active subagents count when subagents > 0")
        // memoized rail cache, ProjectLookup, owner task composer, TZ headers, older done pagination, update progress label
        let perfStore = IdeStore(defaults: defaults, startPolling: false); perfStore.projects = [ProjectItem(slug: "hive", title: "Hive", path: "/tmp/hive", leadAgentId: 91, doneCount: 40)]; perfStore.tasks = work5 + [TaskItem(id: 48101, title: "Sign form", status: "open", project: "hive", need: "", updated: 500, assignee: "owner")]
        precondition(perfStore.cachedFolderProjects.count == 1 && perfStore.cachedFolderProjects.first?.slug == "hive" && perfStore.cachedActiveSubagentMap.isEmpty, "cachedFolderProjects & activeSubagentMap must derive and memoize cleanly")
        perfStore.olderDoneTasksByProject["hive"] = [TaskItem(id: 48131, title: "Archived Done", status: "done", project: "hive", need: "", updated: 50, reviewedAt: 0)]; perfStore.selectedChat = 48131
        precondition(perfStore.task?.id == 48131 && perfStore.olderDoneTasks(for: "hive").map(\.id) == [48131], "olderDoneTasks must resolve for Done pagination and task detail fallback")
        perfStore.markPanelTaskReadImmediately(48131, persist: false, nowMs: 1000); precondition((perfStore.olderDoneTask(id: 48131)?.reviewedAt ?? 0) > 0, "markPanelTaskReadImmediately must update loaded older done task")
        precondition(IdeStore.updateInstallProgressLabel(detail: "Building and notarizing newest local Hive update…") == "Building local update…" && IdeStore.updateInstallProgressLabel(detail: "[phase 2/5] Compiling") == "Building local update…" && IdeStore.updateInstallProgressLabel(detail: "Downloading Hive abc1234…") == "Downloading update…", "updateInstallProgressLabel must distinguish local build vs download")
        // local-only drafts + FileViewerModel.computeLocalGitDiff for uncommitted & untracked files + DiffFileSection rawSlice
        var owcCount = 0; let owcSub = perfStore.objectWillChange.sink { _ in owcCount += 1 }; perfStore.setSessionDraftSilently("chat:new", "hello fast typing"); perfStore.draftBinding(for: "task:48101").wrappedValue = "task fast typing"
        precondition(owcCount == 0 && perfStore.input == "hello fast typing" && perfStore.draft(for: "task:48101") == "task fast typing" && perfStore.draftSaveTasks.isEmpty && perfStore.dirtyDraftKeys.isEmpty, "typing drafts must be 100% local")
        let prevRev = perfStore.draftSyncRev; perfStore.appendDictatedText("dictated", forKey: "task:48101"); precondition(perfStore.draftSyncRev != prevRev && perfStore.draft(for: "task:48101").contains("dictated") && owcCount > 0); _ = owcSub
        let gitTmp = FileManager.default.temporaryDirectory.appendingPathComponent("hive-diff-test-\(UUID().uuidString)"); try? FileManager.default.createDirectory(at: gitTmp, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: gitTmp) }; _ = IdeStore.runSync("/usr/bin/git", ["init", "-q"], cwd: gitTmp.path, pathEnv: ""); _ = IdeStore.runSync("/usr/bin/git", ["config", "user.email", "t@example.com"], cwd: gitTmp.path, pathEnv: ""); _ = IdeStore.runSync("/usr/bin/git", ["config", "user.name", "T"], cwd: gitTmp.path, pathEnv: ""); let tf = gitTmp.appendingPathComponent("sample.txt"); try? "alpha\n".write(to: tf, atomically: true, encoding: .utf8); _ = IdeStore.runSync("/usr/bin/git", ["add", "sample.txt"], cwd: gitTmp.path, pathEnv: ""); _ = IdeStore.runSync("/usr/bin/git", ["commit", "-q", "-m", "init"], cwd: gitTmp.path, pathEnv: ""); try? "alpha\nbeta\n".write(to: tf, atomically: true, encoding: .utf8); let locDiff = FileViewerModel.computeLocalGitDiff(localPath: tf.path); _ = IdeStore.runSync("/usr/bin/git", ["add", "sample.txt"], cwd: gitTmp.path, pathEnv: ""); _ = IdeStore.runSync("/usr/bin/git", ["commit", "-q", "-m", "add beta"], cwd: gitTmp.path, pathEnv: ""); let prevCommitDiff = FileViewerModel.computeLocalGitDiff(localPath: tf.path); let uf = gitTmp.appendingPathComponent("newfile.txt"); try? "brandnew\n".write(to: uf, atomically: true, encoding: .utf8); let untDiff = FileViewerModel.computeLocalGitDiff(localPath: uf.path); precondition(locDiff.contains("+beta") && prevCommitDiff.contains("+beta") && untDiff.contains("+brandnew") && multiDiffSecs[0].rawSlice.contains("diff --git a/a.swift"), "local git diff, HEAD~1 fallback, & rawSlice failed")
        // Primary project lead stability: prefer active/local external session and prevent hidden siblings from inflating unreadDoneCount
        let stabLeadOld = TaskItem(id: 8010, title: "Old lead done", status: "done", project: "stab-p", need: "", updated: 9000, agentId: 801, reviewedAt: 9000, outcomeAt: 9000); let stabExtAct = TaskItem(id: 8020, title: "Active local ext", status: "working", project: "stab-p", need: "", updated: 4000, mode: "external", agentId: 802, agentRole: "external", agentName: "antigravity:live-mac", sessionIsExternal: true, executionTarget: "mac"); let stabProj = [ProjectItem(slug: "stab-p", title: "Stab", path: "/tmp/stab-p", leadAgentId: 801, doneCount: 1, unreadDoneCount: 0)]
        let stabLeadRes = CalmRailModel.buildProjectLead(slug: "stab-p", allTasks: [stabLeadOld, stabExtAct], projects: stabProj); let stabSum = CalmRailModel.buildProjects(tasks: [stabLeadOld, stabExtAct], projects: stabProj).first { $0.slug == "stab-p" }
        precondition(stabLeadRes.leadAgent?.representative.id == 8020 && stabSum?.focusTask?.id == 8020, "Active local external session must win primary project lead over idle stored lead")
        let hidSib15 = (0..<15).map { i in TaskItem(id: 8100 + i, title: "Hidden sib \(i)", status: "done", project: "flicker-p", need: "", updated: Int64(8000 + i), agentId: 811, reviewedAt: 0, outcomeAt: Int64(8000 + i)) }; let visExtRead = [TaskItem(id: 8201, title: "Ext read 1", status: "done", project: "flicker-p", need: "", updated: 5000, mode: "external", agentId: 812, agentRole: "external", agentName: "antigravity:local", reviewedAt: 5000, outcomeAt: 5000), TaskItem(id: 8202, title: "Ext read 2", status: "done", project: "flicker-p", need: "", updated: 5100, mode: "external", agentId: 812, agentRole: "external", agentName: "antigravity:local", reviewedAt: 5100, outcomeAt: 5100)]
        let flProj = [ProjectItem(slug: "flicker-p", title: "Flicker", path: "/tmp/flicker-p", leadAgentId: 0, doneCount: 17, unreadDoneCount: 15)]; let flLead = CalmRailModel.buildProjectLead(slug: "flicker-p", allTasks: hidSib15 + visExtRead, projects: flProj); let flSum = CalmRailModel.buildProjects(tasks: hidSib15 + visExtRead, projects: flProj).first { $0.slug == "flicker-p" }
        precondition(flLead.leadAgent?.representative.agentId == 812 && flLead.leadAgent?.unreadDoneCount == 0 && flSum?.unreadDoneCount == 0 && flSum?.doneCount == 2, "Hidden sibling session must not hijack lead or inflate unreadDoneCount from 0 to 15: \(String(describing: flSum))")
        let staleSum = CalmRailModel.buildProjects(tasks: visExtRead, projects: [ProjectItem(slug: "flicker-p", title: "Flicker", path: "/tmp/flicker-p", leadAgentId: 812, doneCount: 2, unreadDoneCount: 15)]).first { $0.slug == "flicker-p" }; let pagedSum = CalmRailModel.buildProjects(tasks: hidSib15 + visExtRead, projects: [ProjectItem(slug: "flicker-p", title: "Flicker", path: "/tmp/flicker-p", leadAgentId: 812, doneCount: 40, unreadDoneCount: 16)]).first { $0.slug == "flicker-p" }
        precondition(staleSum?.unreadDoneCount == 0 && pagedSum?.unreadDoneCount == 1, "Stale unreadDoneCount must clamp to displayed Done tasks while subtracting hidden sibling unreads: stale=\(String(describing: staleSum?.unreadDoneCount)) paged=\(String(describing: pagedSum?.unreadDoneCount))")
        var qDraft = ""; let qEd = ChatEditor(text: Binding(get: { qDraft }, set: { qDraft = $0 }), pendingQuote: .constant(nil), pendingElement: .constant(nil), pendingAttachments: .constant([]), submit: { _ in true }, attach: { _ in }, attachmentError: {}); let qCoord = ChatEditor.Coordinator(qEd); let qTv = ChatTextView(); qTv.isEditable = true; qTv.delegate = qCoord; qCoord.bind(qTv)
        qTv.insertElement(WorkspaceElementRef(label: "Mobile shot", selector: "img", tag: "img", text: "Mobile shot", frameHref: "/api/files/7-shot.png", cropPath: "")); qCoord.pushToBinding(qTv.encodedText); qCoord.reconcileExternalText(qDraft, into: qTv); qTv.insertQuote("Selected line"); qCoord.pushToBinding(qTv.encodedText); qCoord.reconcileExternalText(qDraft, into: qTv)
        precondition(qTv.encodedText.contains("\(ChatTextView.elemStart)") && qTv.encodedText.contains("\(ChatTextView.quoteStart)Selected line\(ChatTextView.quoteEnd)") && qDraft == qTv.encodedText, "insertElement/insertQuote must persist in encodedText and survive reconcileExternalText: \(qTv.encodedText)")
        // Large (>25 MB) local files attach as zero-copy local-path-reference inline chips instead of being rejected
        let attDir = FileManager.default.temporaryDirectory.appendingPathComponent("hive-att-\(UUID().uuidString)"); try! FileManager.default.createDirectory(at: attDir, withIntermediateDirectories: true); defer { try? FileManager.default.removeItem(at: attDir) }
        let bigMov = attDir.appendingPathComponent("Untitled.mov"), smallTxt = attDir.appendingPathComponent("notes.txt"), missingMov = attDir.appendingPathComponent("missing.mov"), lockedMov = attDir.appendingPathComponent("locked.mov")
        try! Data(repeating: 0x42, count: 1024).write(to: bigMov); try! Data("ok".utf8).write(to: smallTxt); try! Data("x".utf8).write(to: lockedMov); try? FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: lockedMov.path); defer { try? FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: lockedMov.path) }
        var copiedBig = false, copiedSmall = false; let stagedBig = try! PendingAttachment.stageForComposer(bigMov, maxUploadBytes: 512, copySmall: { copiedBig = true; return $0 }), stagedSmall = try! PendingAttachment.stageForComposer(smallTxt, maxUploadBytes: 512, copySmall: { copiedSmall = true; return $0 })
        precondition(stagedBig.isLocalPathRef && stagedBig.name == "Untitled.mov" && stagedBig.localPath == bigMov.standardizedFileURL.path && stagedBig.fileSize == 1024 && !copiedBig && !stagedSmall.isLocalPathRef && copiedSmall && PendingAttachment.from(url: missingMov, maxUploadBytes: 512) == nil && (geteuid() == 0 || PendingAttachment.from(url: lockedMov, maxUploadBytes: 512) == nil), "PendingAttachment local-path-ref staging failed")
        let movTv = ChatTextView(); movTv.insertText("Trim ", replacementRange: movTv.selectedRange()); movTv.insertAttachmentURL(bigMov, maxUploadBytes: 512); movTv.insertAttachmentURL(smallTxt, maxUploadBytes: 512)
        let movEx = Composer.extractInlineAttachments(movTv.encodedText, maxUploadBytes: 512), outboxPart = PendingAttachment.partitionForOutbox(text: "Trim", files: [bigMov, smallTxt], maxUploadBytes: 512), logTv = ChatTextView(); logTv.setEncodedText(OwnerInlineMessageView.encodedFromLog(movEx.text))
        var parsedChipPath = "", parsedChipLabel = ""; logTv.textStorage?.enumerateAttribute(.attachment, in: NSRange(location: 0, length: logTv.textStorage?.length ?? 0), options: []) { v, _, _ in if let f = v as? InlineFileAttachment, parsedChipPath.isEmpty { parsedChipPath = f.path; parsedChipLabel = (f.attachmentCell as? InlinePillAttachmentCell)?.displayText ?? "" } }
        precondition(movEx.files == [smallTxt.standardizedFileURL] && movEx.text.contains("[File: Untitled.mov (local Mac path: \(bigMov.standardizedFileURL.path), 1.0 KB)]") && outboxPart.uploadPaths == [smallTxt.path] && outboxPart.text.contains(bigMov.standardizedFileURL.path) && parsedChipPath == bigMov.standardizedFileURL.path && parsedChipLabel == "Untitled.mov", "Inline extraction, outbox partition, and log round-trip failed")
        var sendDone = false, uploadedNames: [String] = [], okRes: IdeStore.AttachmentSendResolution? = nil, missRes: IdeStore.AttachmentSendResolution? = nil
        Task { okRes = await IdeStore.resolveAttachmentsForSend(draft: "Trim", files: [bigMov, smallTxt], maxUploadBytes: 512) { att, d in await MainActor.run { uploadedNames.append(att.name) }; return d.count == 2 ? "/api/files/notes.txt" : nil }; missRes = await IdeStore.resolveAttachmentsForSend(draft: "Hi", files: [missingMov], maxUploadBytes: 512) { _, _ in "/api/files/bad" }; await MainActor.run { sendDone = true } }
        while !sendDone && Date() < Date().addingTimeInterval(2.0) { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
        precondition(sendDone && uploadedNames == ["notes.txt"] && okRes == .resolved(parts: ["Trim", "[File: Untitled.mov (local Mac path: \(bigMov.standardizedFileURL.path), 1.0 KB)]", "Attachment: /api/files/notes.txt"]), "resolveAttachmentsForSend failed: \(uploadedNames) \(String(describing: okRes))")
        if case let .failed(fn, msg) = missRes { precondition(fn == "missing.mov" && msg.contains("Couldn't attach") && !msg.contains("25 MB"), "Missing file error failed: \(msg)") } else { preconditionFailure("Missing file must fail cleanly") }
        let _ = LazyCard { EmptyView() }; let _ = FlatHairlineList { EmptyView() }; let _ = Spinner(); print("PASS: all Mac HiveIDE unit tests")
    }
}
SWIFT
sh automation/desktop/chat_static.test.sh
if [ "$(uname -s)" = "Darwin" ]; then
    swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/chat-tests"
    "$testdir/chat-tests"
else
    echo "PASS: static Mac HiveIDE guards (skipped Darwin-only swiftc harness on $(uname -s))"
fi
bash automation/desktop/sidebar_state.test.sh
bash automation/desktop/media_audio.test.sh
