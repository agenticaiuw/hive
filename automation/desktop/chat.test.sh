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
import AppKit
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
        // R315: Logs keep all two-way agent replies intact and only deduplicate exact done echoes of an agent reply.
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
        let reading = ChatScrollPosition(offset: 240, content: 2000, viewport: 600)
        precondition(!reading.nearBottom && !reading.nearTop, "Reading older messages must not follow new content")
        let bottom = ChatScrollPosition(offset: 1350, content: 2000, viewport: 600)
        precondition(bottom.nearBottom && !bottom.nearTop, "The latest messages should continue following")
        let top = ChatScrollPosition(offset: 100, content: 2000, viewport: 600)
        precondition(top.nearTop && !top.nearBottom, "Scrolling near the top should request older messages")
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
            ["who": "session input", "text": "Original full instructions"],
            ["who": "model input", "text": "Worker turn input"],
        ]
        let entries = IdeStore.entries(rows, inTask: true)
        precondition(entries.count == 3 && !entries.contains { $0.who == "model input" }, "Session instructions stay visible while repetitive model input turns are hidden")
        precondition(entries[1].who == "orchestrator", "Orchestrator must retain attribution")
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
        let bioFact = Fact(id: 2, section: "Facts", key: "hometown", value: "Madison", group: "", origin: .empty, category: "biography")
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
        precondition(first.catchupQueue.contains { $0.id == doneTask.id })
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
        precondition(AppDelegate.targetActivationPolicy(hasVisibleMainWindow: false) == .accessory && AppDelegate.targetActivationPolicy(hasVisibleMainWindow: true) == .regular, "Closing or Cmd+Q to menu bar must switch activationPolicy to .accessory; reopening restores .regular (R440)")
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
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false) == .cancel, "Esc must cancel active transcription immediately (#2097)")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: true) == .cancel, "Esc must cancel active transcription regardless of armed flag")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: 1.0, transcribing: false, armed: false, hasFloatingOverlay: true) == .dismissOverlay, "Floating overlay above active recording must be dismissed first without cancelling voice")
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: false, hasFloatingOverlay: true) == .dismissOverlay, "Floating overlay above active transcription must be dismissed first without cancelling voice")
        // Silence detection (#2097): reject zero/low-energy/short/single-click clips before launching transcription while preserving soft real speech.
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
        precondition(shortCaps.noPartialSeconds <= 6.0 && shortCaps.maxSeconds <= 12.0 && longCaps.maxSeconds > shortCaps.maxSeconds, "Short clips must cap stall/overall timeouts (<=6s/12s) while longer clips scale safely")
        // WAV file silence detection + Esc state transitions (.transcribing -> .idle) + overlay priority above active voice (#2097):
        let silentWav = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("hive-silent-\(UUID().uuidString).wav")
        defer { try? FileManager.default.removeItem(at: silentWav) }
        var wavBytes = Data("RIFF".utf8)
        var riffSize = UInt32(36 + 32_000 * 2).littleEndian; wavBytes.append(Data(bytes: &riffSize, count: 4))
        wavBytes.append(Data("WAVEfmt ".utf8))
        var fmtSize = UInt32(16).littleEndian; wavBytes.append(Data(bytes: &fmtSize, count: 4))
        var pcmFmt = UInt16(1).littleEndian, chs = UInt16(1).littleEndian; wavBytes.append(Data(bytes: &pcmFmt, count: 2)); wavBytes.append(Data(bytes: &chs, count: 2))
        var sr16k = UInt32(16_000).littleEndian, byteRate = UInt32(32_000).littleEndian; wavBytes.append(Data(bytes: &sr16k, count: 4)); wavBytes.append(Data(bytes: &byteRate, count: 4))
        var blockAlign = UInt16(2).littleEndian, bps = UInt16(16).littleEndian; wavBytes.append(Data(bytes: &blockAlign, count: 2)); wavBytes.append(Data(bytes: &bps, count: 2))
        wavBytes.append(Data("data".utf8))
        var dataSize = UInt32(32_000 * 2).littleEndian; wavBytes.append(Data(bytes: &dataSize, count: 4))
        wavBytes.append(Data(count: 32_000 * 2))
        try? wavBytes.write(to: silentWav)
        precondition(VoiceEngine.isSilentAudio(wavURL: silentWav) && !VoiceEngine.hasSpeechEnergy(wavURL: silentWav), "Silent WAV file must short-circuit before transcription")
        let ve = VoiceEngine(loadHistory: false)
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
        ve.setPhaseForControl(target: .superwhisper, phase: .listening(Date()))
        var quickBarDismissed = 0
        precondition(OverlayEscapeStack.shared.dismissTopmostOverlay(quickBarVisible: true, quickBarWindow: nil, dismissQuickBar: { quickBarDismissed += 1 }, voiceTarget: ve.target), "Open QuickBar above superwhisper recording must be dismissed first on Esc")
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
        // ChatScrollPosition content-growth pinning: async image load while following must keep pinned at bottom; scrolling up unpins.
        let beforeImg = ChatScrollPosition(offset: 400, content: 1000, viewport: 600)
        let afterImg = ChatScrollPosition(offset: 400, content: 1320, viewport: 600)
        let grew = ChatScrollPosition.nextFollowing(wasFollowing: true, old: beforeImg, new: afterImg)
        precondition(grew.following && grew.pinToBottom, "Async image growth while following must stay pinned at bottom instead of stranding user above bottom")
        let scrolledUp = ChatScrollPosition(offset: 200, content: 1000, viewport: 600)
        let upRes = ChatScrollPosition.nextFollowing(wasFollowing: true, old: beforeImg, new: scrolledUp)
        precondition(!upRes.following && !upRes.pinToBottom, "Deliberate user upward scroll must unpin from bottom")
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
        // Collapsed Workspace reply preview must flatten & cap long multi-paragraph replies so 'Hide reply' shrinks cleanly instead of expanding upward.
        let longReply = "### How an email newsletter should be formatted\n\n1. Lead with a clear Subject + 1-sentence TL;DR: Discord messages live in a chat stream, while emails compete in an inbox. Give readers the takeaway in the first 2 lines.\n\n2. Group into 3 short section headers instead of two long Discord blocks."
        let collapsedPreview = ObjectiveDashboardView.collapsedPreview(longReply)
        precondition(!collapsedPreview.contains("\n") && collapsedPreview.count <= 160 && collapsedPreview.hasSuffix("…"), "Collapsed reply preview must be compact single-paragraph <=160 chars")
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
        // Redundant truncated live status line suppression.
        precondition(ObjectiveDashboardView.isRedundantLiveLine("Detected your iPhone plugged into Mac! Checking USB…", latest: "Detected your iPhone plugged into Mac! Checking USB pairing right now."), "Truncated duplicate of latest reply must not render twice")
        precondition(!ObjectiveDashboardView.isRedundantLiveLine("Running final tests…", latest: "Detected your iPhone plugged into Mac!"), "Distinct live progress must still display")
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
        let detBlocks = RichOutcomeParser.parse("Lead summary.\n\n<details><summary>Evidence</summary>\n- Item A\n- Item B\n</details>")
        precondition(detBlocks == [.document("Lead summary."), .collapsible("Evidence", "- Item A\n- Item B")], "RichOutcomeParser must parse <details><summary> into native collapsible sections without raw tags")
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
        // #2223/#2224/#2225: recursive bold+link + file:/// & hive:/// links, bulleted/local image resolution, and Dock reopen even when floating NSPanels exist:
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
        precondition(Composer.extractFollowUpIds("\(fuTok) check option 2") == [2303] && Composer.formatInlineMessage("\(fuTok) check option 2") == "> Follow up on “Home prototypes”\n\ncheck option 2", "Inline Follow-up chip must encode, extract task ID, and format markdown cleanly (R387)")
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
        // #1814/#1817/#1819/#1820 + instant click-in sidebar read:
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
        // Consolidated Home grouping: ONE unified Agents list sorted strictly by most recently updated activity descending (R381), never hiding sessions with unread checklist tasks in Digest -> Finished/Paused.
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
        precondition(g1.agents.map(\.focus.id) == [2101, 2102, 2103, 2106, 2107, 2111, 2108, 2109, 2110], "Unified Agents must sort strictly by recency descending and keep read (0 unread) sessions visible (R381/R383): \(g1.agents.map(\.focus.id))")
        let hiddenCheckSess = g1.agents.first { $0.focus.id == 2111 }
        precondition(hiddenCheckSess != nil && hiddenCheckSess!.unreadCount == 2 && hiddenCheckSess!.hasUnread, "Reviewed focus session with 2 older unread checklist tasks must stay in Agents with unreadCount == 2")
        precondition(g1.scheduled.map(\.focus.id) == [2104, 2105], "Only scheduled sessions belong in Digest -> Scheduled")
        let rowContent = AgentsPage.homeRowContent(for: extIdle)
        precondition(rowContent.heading == "External Session" && rowContent.detail == "Finished turn and verified tests", "Idle row must show sessionTitle and latest progress summary")
        // Marking sessions read (0 unread) keeps them visible in recency order on Home (R383) instead of making them disappear.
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
        // InfluenceDisclosureView: resolve full rule/memory titles, details, quotes, and bi-directional open targets (R262).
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
        precondition(fStore.openOwnerTasks.map(\.id) == [26171, 26172])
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
        // #2883 Per-task inline decision isolation: viewing T_other or a task with mismatched clarifyTaskId NEVER renders T_waiting's decision card.
        let isoOpt = ClarifyOption(index: 0, label: "Ship now", detail: "Deploy immediately", recommended: true)
        let tWaiting = TaskItem(id: 28831, title: "Confirm deploy", status: "needs", project: "demo-app", need: "Ship this release?", updated: 6000, mode: "checklist", workspaceDecision: true, question: "Ship this release?", agentId: 77, clarifyOptions: [isoOpt], clarifyTaskId: 28831)
        let tOther = TaskItem(id: 28832, title: "Inspect metrics", status: "done", project: "demo-app", need: "", updated: 6100, outcome: "All metrics green.", mode: "checklist", agentId: 77)
        let tMismatched = TaskItem(id: 28833, title: "Other wait", status: "needs", project: "demo-app", need: "Paste token", updated: 6050, mode: "checklist", workspaceDecision: true, question: "Ship this release?", agentId: 77, clarifyOptions: [isoOpt], clarifyTaskId: 28831)
        let isoAll = [tWaiting, tOther, tMismatched]
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tWaiting, dashboard: true, allTasks: isoAll, answeredKey: nil)?.id == 28831, "Waiting task must render its own inline decision card")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tOther, dashboard: true, allTasks: isoAll, answeredKey: nil) == nil, "Viewing T_other must NEVER render T_waiting's decision card")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tMismatched, dashboard: true, allTasks: isoAll, answeredKey: nil) == nil && !TaskOutcomeWorkspaceView.waitingDisplay(item: tMismatched, detail: nil).hasClarifyCard, "Mismatched clarifyTaskId must NEVER render another task's decision card")
        // Fast-typing burst coalescing invariants (#2880)
        precondition(ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "", next: "a", elapsedSinceLastEdit: 0.01, deferredDuration: 0), "Empty->non-empty must sync immediately")
        precondition(!ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "a", next: "ab", elapsedSinceLastEdit: 0.03, deferredDuration: 0.03), "Rapid burst keystrokes must coalesce instead of triggering full SwiftUI re-render per char")
        precondition(ChatEditor.Coordinator.shouldSyncImmediately(previousSynced: "a", next: "abcdefgh", elapsedSinceLastEdit: 0.03, deferredDuration: 0.30), "Burst checkpoint must sync after max defer window")
        // #2884 Never-override-while-viewing + append-only outcome revision switcher
        let parsedRevs = TaskOutcomeRevision.parseList([["id": 501, "rev": 1, "at": Int64(100_000), "status": "done", "why": "", "need": "", "outcome": "Draft v1 analysis", "outcome_html": "<div>v1</div>", "outcome_diff": "diff --git a/v1 b/v1\n@@ -1 +1 @@\n-a\n+b", "is_current": false], ["id": 0, "rev": 2, "at": Int64(400_000), "status": "done", "why": "", "need": "", "outcome": "Updated v2 analysis", "outcome_html": "<div>v2</div>", "outcome_diff": "", "is_current": true]])
        let pinnedV1 = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 1, showAll: false), switchedV2 = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 2, showAll: false), allRevs = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: 1, showAll: true), freshDef = TaskOutcomeWorkspaceView.resolveDisplayedRevision(history: parsedRevs, pinnedRev: nil, showAll: false)
        let h1 = TaskOutcomeWorkspaceView.revisionHeaderLabel(rev: parsedRevs[0], isLatest: false, nowMs: 400_000), h2 = TaskOutcomeWorkspaceView.revisionHeaderLabel(rev: parsedRevs[1], isLatest: true, nowMs: 400_000)
        precondition(TaskOutcomeRevision.parseList(nil).isEmpty && parsedRevs.count == 2 && parsedRevs[0].id == 501 && !parsedRevs[0].isCurrent && parsedRevs[1].id == 0 && parsedRevs[1].isCurrent, "TaskOutcomeRevision.parseList must parse archived and current revisions chronologically")
        precondition(pinnedV1.displayed?.rev == 1 && pinnedV1.displayed?.outcome == "Draft v1 analysis" && pinnedV1.hasNewerUpdate && !pinnedV1.showAll && switchedV2.displayed?.rev == 2 && !switchedV2.hasNewerUpdate && freshDef.displayed?.rev == 2 && !freshDef.hasNewerUpdate, "Pin-while-viewing must hold v1 with hasNewerUpdate when v2 arrives and switch cleanly to v2")
        precondition(allRevs.showAll && !allRevs.hasNewerUpdate && allRevs.history.map(\.rev) == [1, 2] && h1 == "v1 — 5m ago" && h2 == "Latest — now" && !h1.contains("·") && !h2.contains("·"), "All (N) must keep chronological order and calm em-dash headers: \(h1) | \(h2)")
        // #2874 Structured Multi-Field Review + #2878 Calm Rail v5 unit tests
        let rawClarify: [String: Any] = ["id": 91, "task_id": 28741, "question": "Confirm release parameters", "why": "Double-check before rollout", "submit_label": "Approve defaults", "fields": [["id": "env", "label": "Target environment", "kind": "choice", "options": [["label": "Staging"], ["label": "Production"]], "default": "Staging", "hint": "Rollout target"], ["id": "org", "label": "Org slug", "kind": "text", "default": "", "placeholder": "org-acme", "required": true], ["id": "notify", "label": "Notify Slack", "kind": "toggle", "default_value": true], ["id": "channels", "label": "Channels", "kind": "multi", "options": ["Web", "Mac", "iOS"], "default": ["Mac"]], ["id": "ack", "label": "Checked diff", "kind": "confirm", "default": false, "required": true]]]
        let parsedClarify = ClarifyPrompt.parse(rawClarify)
        precondition(parsedClarify != nil && parsedClarify!.id == 91 && parsedClarify!.taskId == 28741 && parsedClarify!.fields.count == 5 && parsedClarify!.fields[0].options == ["Staging", "Production"] && parsedClarify!.fields[2].defaultValue == "true" && parsedClarify!.fields[3].defaultValue == "Mac")
        var revState = StructuredReviewState(fields: parsedClarify!.fields)
        precondition(!revState.isModified && revState.primaryButtonLabel == "Approve defaults" && !revState.canSubmit && revState.missingRequiredFields.map(\.id) == ["org", "ack"])
        revState.setValue("org-hive", for: "org"); revState.setBool(true, for: "ack"); revState.setValue("Production", for: "env"); revState.toggleMultiOption("iOS", for: "channels")
        let revSummary = revState.formattedSummary(note: "Ship after QA"), revAnswers = revState.answersPayload()
        precondition(revState.isModified && revState.editedCount == 4 && revState.canSubmit && revState.primaryButtonLabel == "Submit choices" && revAnswers["env"] == "Production" && revAnswers["channels"] == "Mac, iOS" && revSummary.contains("- Target environment: Production") && revSummary.contains("- Notify Slack: Yes") && revSummary.contains("- Checked diff: Confirmed") && revSummary.contains("Note: Ship after QA"))
        revState.resetToDefaults(); precondition(!revState.isModified && revState.primaryButtonLabel == "Approve defaults")
        let tStruct = TaskItem(id: 28741, title: "[blocked] Ship release", status: "needs", project: "hive-app", need: "Review params", updated: 7000, mode: "checklist", workspaceDecision: false, question: "Confirm release parameters", clarifyTaskId: 28741, clarifyId: 91, clarifyFields: parsedClarify!.fields)
        let tExt = TaskItem(id: 28781, title: "External Codex run", status: "working", project: "hive-app", need: "", updated: 7100, mode: "external", agentRole: "external", agentName: "codex:abc")
        precondition(TaskOutcomeWorkspaceView.inlineDecision(for: tStruct, dashboard: true, allTasks: [tStruct], answeredKey: nil)?.id == 28741 && TaskOutcomeWorkspaceView.waitingDisplay(item: tStruct, detail: nil).hasClarifyCard)
        // Unified interface: distinct task titles (never repeating sessionTitle), agent session grouping, and canonical project slugs
        let tSibling1 = TaskItem(id: 28782, title: "Fix camera alignment drift", status: "working", project: "/tmp/demo-app", need: "", updated: 7200, sessionTitle: "Shared Session Heading", mode: "external", agentId: 90, agentRole: "external", agentName: "codex:abc")
        let tSibling2 = TaskItem(id: 28783, title: "Add unit test coverage", status: "open", project: "Demo App", need: "", updated: 7150, sessionTitle: "Shared Session Heading", mode: "external", agentId: 90, agentRole: "external", agentName: "codex:abc")
        precondition(CalmRailModel.readableColumnMaxWidth == 740 && CalmRailModel.transferButtonLabel(for: tExt) == "Transfer to Hive" && CalmRailModel.transferDirection(for: tExt) == "to_hive" && CalmRailModel.transferButtonLabel(for: tStruct) == nil && CalmRailModel.transferDirection(for: tStruct) == nil)
        let rtCloudRun = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28790, title: "Cloud work", status: "working", project: "hive-app", need: "", updated: 7200, device: "Cloud VM · hive-vm"))
        let rtCloudMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28791, title: "Cloud mac", status: "working", project: "hive-app", need: "", updated: 7200, device: "Cloud VM · hive-vm → Evan MacBook"))
        let rtCloudIdle = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28792, title: "Cloud idle", status: "done", project: "hive-app", need: "", updated: 7200, device: "Cloud VM"))
        let rtCloudWait = CalmRailModel.sessionRuntimeStatus(for: tStruct, tasks: [tStruct], vmConnected: true)
        let rtCloudErr = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28793, title: "Cloud err", status: "needs", project: "hive-app", need: "Fix", updated: 7200, device: "Cloud VM", needsIsError: true))
        let rtLocalMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28794, title: "Mac work", status: "working", project: "hive-app", need: "", updated: 7200, device: "This Mac"))
        let rtExtMac = CalmRailModel.sessionRuntimeStatus(for: TaskItem(id: 28795, title: "Ext mac", status: "working", project: "hive-app", need: "", updated: 7200, mode: "external", device: "Evan MacBook", agentRole: "external"))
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
        precondition(builtAgents.agents.count == 2 && builtAgents.ownerTasks.map(\.id) == [28784] && builtAgents.taskCount == 4, "Project must list all clickable agent sessions (including 1-task sessions) separately from owner tasks")
        let sharedAg = builtAgents.agents.first(where: { $0.id == tSibling1.groupKey })!
        precondition(sharedAg.title == "Shared Session Heading" && sharedAg.tasks.map(\.id) == [28782, 28783], "Agent session must preserve stable founding sessionTitle across sibling tasks")
        let agMetaWait = CalmRailModel.agentRowRightMeta(for: builtAgents.agents.first(where: { $0.waitingCount > 0 })!, now: 8000)
        let agMetaWork = CalmRailModel.agentRowRightMeta(for: sharedAg, now: 8000)
        precondition(agMetaWait.isException && agMetaWait.text == "Waiting" && !agMetaWork.isException && agMetaWork.text == "Running, 2 tasks" && !agMetaWork.text.contains("·"))
        // #3051 Unread green dot vs read done dimming + #3053 shared session draft across sibling tasks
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
        // #3855 Task-detail composer draft isolation (typing/dictating in task overlay never overwrites or clears session draft)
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
        // #3860 Task status glyph distinctness (running spinner vs unread green checkmark vs read dim checkmark vs amber waiting)
        precondition(TaskStatusIcon(task: tExt).kind == .running, "Running task must show spinning ring glyph")
        precondition(TaskStatusIcon(task: tDoneUnread).kind == .unreadDone, "Unread done task must show emerald checkmark badge glyph")
        precondition(TaskStatusIcon(task: tDoneRead).kind == .readDone, "Read done task must show dim checkmark glyph")
        precondition(TaskStatusIcon(task: tStruct).kind == .waiting && TaskStatusIcon(task: tNeedsErr).kind == .error, "Waiting/error tasks must use distinct waiting/error glyphs")
        // #3900 Exact 4 filter tabs (Not started, In progress, Unread, Done), default Unread, scoped persistence
        let fTabs1 = CalmRailModel.taskFilterTabs(notStarted: 1, inProgress: 2, unread: 1, done: 3)
        precondition(fTabs1.map(\.id) == ["not_started", "in_progress", "unread", "done"] && fTabs1.map(\.label) == ["Not started (1)", "In progress (2)", "Unread (1)", "Done (3)"], "Filter tabs must use exact 4 labels in order")
        precondition(CalmRailModel.taskFilterTabs(notStarted: 0, inProgress: 0, unread: 0, done: 0).isEmpty, "Filter bar must hide when total is 0")
        precondition(CalmRailModel.effectiveTaskFilter(current: "all", tabs: fTabs1) == "unread" && CalmRailModel.effectiveTaskFilter(current: "waiting", tabs: fTabs1) == "unread", "Invalid or legacy filter must default to unread")
        let depTask = TaskItem(id: 39001, title: "Dep open", status: "open", project: "demo-app", need: "", updated: 1, dependsOn: [39000])
        let waitOnTask = TaskItem(id: 39002, title: "Waiting on", status: "waiting_on", project: "demo-app", need: "", updated: 1)
        let activeOpen = TaskItem(id: 39003, title: "Plain open", status: "open", project: "demo-app", need: "", updated: 1)
        precondition(CalmRailModel.isTaskNotStarted(depTask) && CalmRailModel.isTaskNotStarted(waitOnTask) && !CalmRailModel.isTaskNotStarted(activeOpen), "Not started must include waiting_on and dependent open/queued tasks only")
        precondition(!CalmRailModel.isTaskInProgress(depTask) && CalmRailModel.isTaskInProgress(activeOpen) && CalmRailModel.isTaskInProgress(tExt) && !CalmRailModel.isTaskInProgress(tDoneUnread), "In progress must include non-done, non-dropped, non-dependent tasks")
        precondition(CalmRailModel.matchesTaskFilter(tDoneUnread, filter: "unread") && !CalmRailModel.matchesTaskFilter(tDoneRead, filter: "unread") && CalmRailModel.matchesTaskFilter(tDoneUnread, filter: "done") && CalmRailModel.matchesTaskFilter(tDoneRead, filter: "done"), "Unread and Done filters must match accurately")
        let tfSuite = "hive-task-filter-\(UUID().uuidString)"
        let tfDefaults = UserDefaults(suiteName: tfSuite)!
        defer { tfDefaults.removePersistentDomain(forName: tfSuite) }
        precondition(CalmRailModel.savedTaskFilter(for: "proj:demo-app", defaults: tfDefaults) == "unread", "Default saved filter must be unread")
        CalmRailModel.saveTaskFilter("in_progress", for: "proj:demo-app", defaults: tfDefaults)
        precondition(CalmRailModel.savedTaskFilter(for: "proj:demo-app", defaults: tfDefaults) == "in_progress" && CalmRailModel.savedTaskFilter(for: "sess:a1", defaults: tfDefaults) == "unread", "Saved task filter must persist per scope key")
        // #3006 Zoomable lightbox math + HTML <img> outcome parsing
        let lbFit = ImageLightboxMath.fitMetrics(nativeSize: CGSize(width: 700, height: 1400), viewport: CGSize(width: 1440, height: 900))
        precondition(lbFit.fitSize.height <= 900 * 0.88 + 1 && lbFit.nativeZoom > 1.7 && lbFit.maxZoom >= 6.0, "Tall multi-panel screenshot must compute readable 1:1 nativeZoom")
        let lbZoomed = ImageLightboxMath.zoomAt(zoom: 1.0, pan: .zero, nextZoom: lbFit.nativeZoom, cursor: CGPoint(x: 720, y: 200), viewport: CGSize(width: 1440, height: 900), fitSize: lbFit.fitSize, maxZoom: lbFit.maxZoom)
        precondition(lbZoomed.zoom == lbFit.nativeZoom && lbZoomed.pan.y > 0, "Clicking top panel must zoom into top region")
        let lbReset = ImageLightboxMath.zoomAt(zoom: lbZoomed.zoom, pan: lbZoomed.pan, nextZoom: 1.0, cursor: CGPoint(x: 720, y: 450), viewport: CGSize(width: 1440, height: 900), fitSize: lbFit.fitSize, maxZoom: lbFit.maxZoom)
        precondition(lbReset.zoom == 1.0 && lbReset.pan == .zero, "Resetting zoom to 1.0 must recenter pan to zero")
        let htmlImgBlocks = RichOutcomeParser.parse("Before:\n<img src=\"/api/files/9099\" alt=\"Dark QA panel\">\nAfter")
        precondition(htmlImgBlocks.contains(.image("Dark QA panel", "/api/files/9099")), "RichOutcomeParser must parse HTML <img> tags into clickable enlargable images")
        // #3144 In-app File Viewer target parsing & UnifiedMarkdownBuilder file:// + relative links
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
        // #3138/#3140/#3152 Single lead per project, zero subagents on Agents list, owner tasks separated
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
        precondition(leadRes.ownerTasks.map(\.id) == [904], "Owner tasks must be separated into ownerTasks")
        precondition(CalmRailModel.isSecondaryProjectSubagent(secErr, projects: demoProj) && !CalmRailModel.isSecondaryProjectSubagent(leadTask, projects: demoProj), "Secondary project subagent detector must hide non-lead project agents from Home/Agents")
        let genBuilt = CalmRailModel.buildProjectAgents([leadTask, explicitSub, ownerItem], projects: demoProj)
        precondition(genBuilt.agents.count == 1 && genBuilt.agents[0].tasks.map(\.id) == [901] && genBuilt.ownerTasks.map(\.id) == [904], "buildProjectAgents must never include subagents or owner tasks in Agents list")
        // #3288 Clicking a child_task subagent must inspect it inline without switching selectedChat or wiping parent subagents
        let subStore = IdeStore(defaults: defaults, startPolling: false)
        subStore.tasks = [leadTask, explicitSub]
        subStore.selectedChat = 901
        let childSub = SubagentItem(id: "task-903", kind: "child_task", name: "Explicit subagent", status: "working", prompt: "Do work", summary: "Running", activity: "Running", device: "VM", model: "gemini-4-neon", effort: "high", taskId: 903, updated: 7000, hasHistory: true)
        precondition(!IdeStore.shouldFetchLocalSubagent(childSub) && !IdeStore.shouldFetchLocalSubagent(SubagentItem(id: "agent-51", kind: "project_subagent", name: "Sec", status: "error", prompt: "", summary: "", activity: "", device: "", model: "", effort: "", taskId: 902, updated: 6000, hasHistory: true)) && IdeStore.shouldFetchLocalSubagent(SubagentItem(id: "uuid-abc", kind: "inner", name: "Inner", status: "working", prompt: "", summary: "", activity: "", device: "", model: "", effort: "", taskId: 0, updated: 5000, hasHistory: true)), "shouldFetchLocalSubagent must skip server-backed child_task/project_subagent IDs")
        subStore.openSubagentHistory(childSub, parentTaskId: 901)
        precondition(subStore.selectedChat == 901 && subStore.inspectedSubagent?.id == "task-903" && subStore.inspectedSubagentParentTaskId == 901 && !subStore.subagents.isEmpty, "openSubagentHistory for child_task must keep selectedChat on parent and preserve parent subagents list")
        // #3323 Mac UnifiedMarkdownBuilder renders inline & display LaTeX math with baselineOffset scripts & symbols without false-matching currency or code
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
        // #3358 Mac ChatScrollPosition keeps following pinned during initial hydration from empty/short content to full log height
        let hydrateNext = ChatScrollPosition.nextFollowing(wasFollowing: true, old: ChatScrollPosition(offset: 0, content: 0, viewport: 600), new: ChatScrollPosition(offset: 0, content: 2800, viewport: 600))
        precondition(hydrateNext.following == true && hydrateNext.pinToBottom == true, "Initial Logs hydration must stay pinned to bottom: \(hydrateNext)")
        let userUpNext = ChatScrollPosition.nextFollowing(wasFollowing: true, old: ChatScrollPosition(offset: 2150, content: 2800, viewport: 600), new: ChatScrollPosition(offset: 1200, content: 2800, viewport: 600))
        precondition(userUpNext.following == false && userUpNext.pinToBottom == false, "Manual scroll-up must unpin Logs following")
        // #3361 Task-scoped composer auto-associates sent messages with that task and Logs renders clickable ↩ task chip
        let assocItem = TaskItem(id: 3220, title: "Merge split session agents", status: "done", project: "hive", need: "", updated: 9000)
        let assocRes = Composer.composeTaskAssociatedSend(composed: "Please remove Cmd+R", followUpIds: [], associatedTask: assocItem)
        precondition(assocRes.targetTaskId == 3220 && assocRes.followUpIds == [3220] && assocRes.text == "> Follow up on “Merge split session agents”\n\nPlease remove Cmd+R", "Task composer must auto-associate sent message: \(assocRes)")
        let logEnc = OwnerInlineMessageView.encodedFromLog(assocRes.text, taskId: 3220)
        precondition(logEnc.contains(ChatTextView.followUpStart) && Composer.extractFollowUpIds(logEnc) == [3220], "Logs owner bubble must render clickable FollowUpAttachment chip: \(logEnc)")
        precondition(crMeta1.title == "Ship release" && crMeta1.rightText == "Waiting" && crMeta1.isException && !crMeta1.rightText.contains("·") && crMeta2.rightText == "Hive" && !crMeta2.isException && crProjs.count == 2 && crProjs.first(where: { $0.slug == "hive-app" })?.waitingCount == 1 && crProjs.first(where: { $0.slug == "demo-app" })?.totalCount == 2 && crViews.first(where: { $0.id == "goals" })?.count == 1)
        // #3422 Waiting-for-owner (`needs`), `idle`, `waiting_on`, and owner tasks must NOT inflate project or agent activeCount
        let genIdle = TaskItem(id: 34221, title: "Idle General Agent", status: "idle", project: "", need: "", updated: 9100, agentId: 701)
        let genWait = TaskItem(id: 34222, title: "Waiting General Agent", status: "needs", project: "", need: "Reply", updated: 9200, agentId: 702)
        let genOwnerWait = TaskItem(id: 34223, title: "Draft article", status: "needs", project: "", need: "", updated: 9300, agentId: 702, assignee: "owner")
        let genBlocked = TaskItem(id: 34224, title: "Up next", status: "waiting_on", project: "", need: "", updated: 9250, agentId: 702)
        let genProjs = CalmRailModel.buildProjects(tasks: [genIdle, genWait, genOwnerWait, genBlocked], projects: [])
        precondition(genProjs.first(where: { $0.slug == "" })?.activeCount == 0 && genProjs.first(where: { $0.slug == "" })?.waitingCount == 1, "General waiting/idle/owner tasks must not inflate activeCount: \(genProjs)")
        let genAgents = CalmRailModel.buildProjectAgents([genIdle, genWait, genOwnerWait, genBlocked], projects: []).agents
        precondition(genAgents.allSatisfy { $0.activeCount == 0 } && genAgents.filter { $0.waitingCount > 0 }.count == 1, "Waiting/idle agent sessions must have activeCount == 0")
        // #3421 AlwaysOnAgent parses enabled, history, gaps, and recent_runs for unified full-page views
        let cmAgent = AlwaysOnAgent(["id": "consolidation_manager", "name": "Consolidation Manager", "status": "watching", "pending_events": 2, "open_decisions": 1, "history": [["at": 1000, "summary_text": "All clean"]]])
        let idxAgent = AlwaysOnAgent(["id": "continuous_indexer", "name": "Index My Life (Continuous)", "enabled": true, "status": "watching", "open_gaps": 1, "gaps": [["id": 5, "scope": "mail", "summary": "Sync mail"]], "recent_runs": [["id": 42, "title": "Index My Life — sync", "status": "done", "updated": 2000]]])
        precondition(cmAgent.history.count == 1 && idxAgent.enabled && idxAgent.gaps.count == 1 && idxAgent.recentRuns.count == 1, "AlwaysOnAgent must parse full detail payloads")
        // #3473/#3474/#3475/#3476/#3478/#3462 Mac UI Redesign: folder projects vs standalone sessions, Cloud vs Local defaultNodes, auto-linked .md/code files, and project-scoped FileViewerTarget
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
        // #3538 Sidebar completed count shows unread done in green and total done quietly when read (never noisy active count)
        let cloudSum = folderProjs.first { $0.slug == "cloud-research" }!
        let macSum = folderProjs.first { $0.slug == "local-app" }!
        precondition(cloudSum.doneCount == 1 && cloudSum.unreadDoneCount == 1 && macSum.doneCount == 1 && macSum.unreadDoneCount == 0, "Project summaries must track doneCount and unreadDoneCount")
        // #3897 / R562 Sidebar rows show ONLY waiting count or unread count (never total done or volatile timestamps)
        let smUnread = CalmRailModel.sidebarCountMeta(waiting: 0, unreadDone: 1, done: 5, active: 8)
        let smRead = CalmRailModel.sidebarCountMeta(waiting: 0, unreadDone: 0, done: 5, active: 8, fallback: "2m")
        let smWait = CalmRailModel.sidebarCountMeta(waiting: 2, unreadDone: 1, done: 5, active: 8)
        precondition(smUnread.text == "1" && smUnread.isGood && smRead.text.isEmpty && !smRead.isGood && smWait.text == "2 waiting" && smWait.isAccent, "sidebarCountMeta must return waiting count, clean green unread count, or empty string")
        // #3478 Auto-link inline code spans and bare prose file paths while never false-matching URLs, emails, versions, or domains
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
        // #3596 Mac HiveIDE Perf & Virtualization: zero-regex IdeStore.summary, background parseDashboardState, server doneCount/unreadDoneCount propagation, and O(N) project focusTask/isCloud
        precondition(IdeStore.summary("{\"done\":true}") == "", "summary must suppress compact JSON")
        precondition(IdeStore.summary("{ \n\t \"a\": 1 }") == "", "summary must suppress whitespace-padded JSON")
        precondition(IdeStore.summary("prefix {{ \"nested\": 2 }}") == "", "summary must suppress nested-brace JSON")
        precondition(IdeStore.summary("[working] {\"done\":true}") == "", "summary must suppress JSON even with [working] prefix")
        precondition(IdeStore.summary("[working] Indexing repo") == "Indexing repo", "summary must strip [working] prefix")
        precondition(IdeStore.summary("[working]") == "[working]", "summary must keep bare [working] without trailing space")
        precondition(IdeStore.summary("{not json} café") == "{not json} café", "summary must preserve non-JSON braces and Unicode")
        let dashJSON = Data("""
        {
          "projects": [{"slug": "perf-proj", "title": "Perf Proj", "path": "/tmp/perf", "lead_agent_id": 99, "default_nodes": ["vm"], "done_count": 142, "unread_done_count": 3}],
          "tasks": [{"id": 5001, "title": "Latest task", "status": "done", "project": "perf-proj", "agent_id": 99, "updated": 10000, "reviewed_at": 10000, "progress": "[working] Running checks", "outcome": "{ \\"done\\": true }"}],
          "now": 20000
        }
        """.utf8)
        let parsedDash = IdeStore.parseDashboardState(data: dashJSON, prevTok: [5001: 4200])
        precondition(parsedDash?.projects?.first?.doneCount == 142 && parsedDash?.projects?.first?.unreadDoneCount == 3, "parseDashboardState must parse done_count and unread_done_count")
        precondition(parsedDash?.tasks?.first?.tokens == 4200 && parsedDash?.tasks?.first?.progress == "Running checks" && parsedDash?.tasks?.first?.outcome == "", "parseDashboardState must preserve prevTok and fast summary rules")
        let perfSums = CalmRailModel.buildProjects(tasks: parsedDash?.tasks ?? [], projects: parsedDash?.projects ?? [], vmConnected: true)
        let perfSum = perfSums.first { $0.slug == "perf-proj" }
        precondition(perfSum?.doneCount == 142 && perfSum?.unreadDoneCount == 3 && perfSum?.focusTask?.id == 5001 && perfSum?.isCloud == true, "buildProjects must propagate server doneCount/unreadDoneCount and precompute focusTask/isCloud: \(String(describing: perfSum))")
        // #3741 Sidebar vs Header isCloud parity for external Mac sessions whose focus task is mode == "checklist"
        let extStateJSON = Data("""
        {
          "projects": [{"slug": "hive", "title": "Hive", "path": "/Users/you/hive", "lead_agent_id": 266, "default_nodes": []}],
          "tasks": [
            {"id": 6001, "title": "Root external Mac session", "status": "done", "project": "hive", "agent_id": 266, "agent_role": "external", "agent_name": "antigravity:sess-mac", "mode": "external", "device": "Evan MacBook", "session_is_external": true, "execution_target": "mac", "updated": 10000, "reviewed_at": 10000},
            {"id": 6002, "title": "Checklist working step", "status": "working", "project": "hive", "agent_id": 266, "mode": "checklist", "device": "", "session_is_external": true, "updated": 11000}
          ],
          "now": 12000
        }
        """.utf8)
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
        // #3711/#3761 Unified project naming across sidebar, breadcrumb, and header: folder-backed projects use exact folder basename only
        precondition(CalmRailModel.canonicalProjectSlug("/Users/you/hive", projects: []) == "hive" && CalmRailModel.projectLabel(for: "/Users/you/hive", projects: []) == "hive", "Raw folder paths must display exact folder basename without title-casing")
        let foundryProj = ProjectItem(slug: "type-foundry", title: "Type Foundry", path: "/Users/you/type-foundry")
        let hiveProjItem = ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive")
        let nonFolderProj = ProjectItem(slug: "research", title: "Research Notes", path: "")
        precondition(CalmRailModel.projectDisplayLabel(slug: "type-foundry", project: foundryProj) == "type-foundry" && CalmRailModel.projectDisplayLabel(slug: "hive", project: hiveProjItem) == "hive" && CalmRailModel.projectDisplayLabel(slug: "research", project: nonFolderProj) == "Research Notes", "Folder-backed projects must always display exact folder basename only")
        let namedDivergent = TaskItem(id: 6101, title: "Fix auth edge case", status: "working", project: "demo-app", need: "", updated: 13000, sessionTitle: "Divergent Session Name", agentId: 50)
        let namedLead = CalmRailModel.buildProjectLead(slug: "demo-app", allTasks: [namedDivergent], projects: demoProj)
        let namedSide = CalmRailModel.buildProjects(tasks: [namedDivergent], projects: demoProj).first { $0.slug == "demo-app" }
        precondition(namedLead.label == "demo-app" && namedLead.leadAgent?.title == "demo-app" && namedSide?.label == "demo-app", "Folder-backed named projects must display exact folder basename consistently in sidebar, breadcrumb, and header")
        // #3710 One-click markAllDoneTasksRead clears unread done dots optimistically per project
        let mStore = IdeStore(defaults: defaults, startPolling: false)
        mStore.now = 20_000
        mStore.projects = [ProjectItem(slug: "demo-app", title: "Demo App", path: "/Users/you/demo-app", doneCount: 2, unreadDoneCount: 2)]
        mStore.tasks = [
            TaskItem(id: 6201, title: "Done 1", status: "done", project: "demo-app", need: "", updated: 15_000, reviewedAt: 0, unreadUpdates: 1),
            TaskItem(id: 6202, title: "Done 2", status: "done", project: "demo-app", need: "", updated: 16_000, reviewedAt: 0, unreadUpdates: 2),
            TaskItem(id: 6203, title: "Other done", status: "done", project: "other-proj", need: "", updated: 16_000, reviewedAt: 0, unreadUpdates: 1),
        ]
        mStore.markPanelTaskReadImmediately(6201, persist: false, nowMs: 20_500)
        precondition(!IdeStore.isPanelTaskUnread(mStore.tasks[0]) && IdeStore.isPanelTaskUnread(mStore.tasks[1]) && mStore.projects[0].unreadDoneCount == 1, "markPanelTaskReadImmediately must decrement matching project unreadDoneCount immediately")
        mStore.recordOptimisticUnread(6201, nowMs: 20_600)
        precondition(IdeStore.isPanelTaskUnread(mStore.tasks[0]) && mStore.projects[0].unreadDoneCount == 2, "recordOptimisticUnread must increment matching project unreadDoneCount immediately")
        mStore.markAllDoneTasksRead(projectSlug: "demo-app", nowMs: 21_000)
        precondition(!IdeStore.isPanelTaskUnread(mStore.tasks[0]) && !IdeStore.isPanelTaskUnread(mStore.tasks[1]) && IdeStore.isPanelTaskUnread(mStore.tasks[2]) && mStore.projects[0].unreadDoneCount == 0, "markAllDoneTasksRead must clear all unread done tasks for the target project only")
        precondition(IdeStore.remoteCheckInterval <= 180, "Mac app must poll GitHub Releases frequently (<=180s)")
        // #3675 Collapsible right-panel Files folder tree
        let treeEntries = [
            ProjectFileEntry(path: "README.md", size: 120),
            ProjectFileEntry(path: "src/ui/App.swift", size: 800),
            ProjectFileEntry(path: "src/core.swift", size: 400),
            ProjectFileEntry(path: "docs/guide.md", size: 300),
        ]
        let fileTree = ProjectFileTreeBuilder.buildTree(from: treeEntries)
        precondition(fileTree.count == 3 && fileTree[0].isFolder && fileTree[0].name == "docs" && fileTree[1].isFolder && fileTree[1].name == "src" && fileTree[1].fileCount == 2 && !fileTree[2].isFolder && fileTree[2].name == "README.md", "File tree must group nested folders and sort folders before files: \(fileTree.map(\.name))")
        let collapsedRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: [], forceExpandAll: false)
        let expandedSrcRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: ["src"], forceExpandAll: false)
        let filteredAllRows = ProjectFileTreeBuilder.flatten(nodes: fileTree, expanded: [], forceExpandAll: true)
        precondition(collapsedRows.count == 3 && expandedSrcRows.count == 5 && filteredAllRows.count == 7, "Folder tree flatten must respect expand/collapse and auto-expand matching branches when filtering: \(collapsedRows.count) / \(expandedSrcRows.count) / \(filteredAllRows.count)")
        // #3670 Clean Logs view filtering (raw JSON, end_turn tails, duplicate system banners, checklist agent prose walls)
        let noisyLog: [ChatEntry] = [
            ChatEntry(id: 1, who: "owner", text: "Check the build"),
            ChatEntry(id: 2, who: "hive", text: "Transferred session to Cloud"),
            ChatEntry(id: 3, who: "hive", text: "Transferred session to Cloud"),
            ChatEntry(id: 4, who: "worker", text: "{\"tool\":\"read_file\",\"arguments\":{\"path\":\"a.swift\"}}"),
            ChatEntry(id: 5, who: "tool", text: "Edited App.swift", stepKind: "edit"),
            ChatEntry(id: 6, who: "agent", text: "Long raw agent prose wall\n{\"done\":true,\"outcome\":\"ok\",\"reply\":\"done\"}"),
            ChatEntry(id: 7, who: "done", text: "Build green\n{\"done\":true,\"outcome\":\"Build green\"}"),
        ]
        let cleanChecklistRows = ChatView.visibleRows(from: noisyLog, hasChecklist: true, showRawReplies: false, isWaiting: false)
        let rawEnabledRows = ChatView.visibleRows(from: noisyLog, hasChecklist: true, showRawReplies: true, isWaiting: false)
        precondition(cleanChecklistRows.count == 4 && rawEnabledRows.count == 5, "Logs view must drop raw JSON, dedup banners, and hide checklist raw agent prose walls unless toggled: \(cleanChecklistRows.count) / \(rawEnabledRows.count)")
        if case .message(let lastDone) = cleanChecklistRows.last {
            precondition(lastDone.text == "Build green", "Trailing end_turn JSON must be stripped from done messages: \(lastDone.text)")
        } else { preconditionFailure("Expected cleaned done message at end of logs") }
        // #3795/#3796 Mac Sidebar Context Menu: archived project filtering, path propagation, path-like slug encoding, and 1-click/confirmed archiveProject
        let archJSON = Data("""
        {
          "projects": [
            {"slug": "active-mac", "title": "Active Mac", "path": "/Users/you/active-mac", "status": "active"},
            {"slug": "active-vm", "title": "Active VM", "path": "", "vm_path": "/opt/active-vm", "status": "active"},
            {"slug": "old-zombie", "title": "Old Zombie", "path": "/Users/you/old-zombie", "status": "archived"}
          ],
          "tasks": [
            {"id": 7951, "title": "Stale archived task", "status": "done", "project": "old-zombie", "updated": 1000}
          ],
          "now": 2000
        }
        """.utf8)
        let archParsed = IdeStore.parseDashboardState(data: archJSON, prevTok: [:])
        let archBuilt = CalmRailModel.buildProjects(tasks: archParsed?.tasks ?? [], projects: archParsed?.projects ?? [])
        precondition(archBuilt.map(\.slug).sorted() == ["active-mac", "active-vm"], "buildProjects must exclude archived projects: \(archBuilt.map(\.slug))")
        precondition(archBuilt.first { $0.slug == "active-mac" }?.path == "/Users/you/active-mac" && archBuilt.first { $0.slug == "active-vm" }?.path == "/opt/active-vm", "CalmRailProjectSummary.path must resolve path else vmPath")
        precondition(CalmRailModel.projectLabel(for: "/Users/you/my-weird_Repo", projects: []) == "my-weird_Repo", "projectLabel must preserve exact folder basename for path-like slugs")
        precondition(IdeStore.encodedProjectSlugPathSegment("/Users/you/my app") == "%2FUsers%2Fyou%2Fmy%20app" && IdeStore.encodedProjectSlugPathSegment("hive") == "hive", "encodedProjectSlugPathSegment must percent-encode slashes and spaces")
        let archStore = IdeStore(defaults: defaults, startPolling: false)
        archStore.projects = [
            ProjectItem(slug: "busy-proj", title: "Busy Proj", path: "/Users/you/busy-proj"),
            ProjectItem(slug: "empty-zombie", title: "Empty Zombie", path: "/Users/you/empty-zombie"),
        ]
        archStore.tasks = [TaskItem(id: 7952, title: "Active work", status: "working", project: "busy-proj", need: "", updated: 2000)]
        archStore.selectedProject = "empty-zombie"
        archStore.archiveProject(slug: "empty-zombie", title: "empty-zombie", hasTasks: false)
        precondition(archStore.pendingArchiveProject == nil && !archStore.projects.contains { $0.slug == "empty-zombie" } && archStore.selectedProject.isEmpty && archStore.lastArchivedProjectSlug == "empty-zombie" && archStore.archivedProjectSeq == 1 && archStore.statusNote == "Archived empty-zombie.", "Empty project archive must execute immediately in 1 click")
        archStore.archiveProject(slug: "busy-proj", title: "busy-proj", hasTasks: true)
        precondition(archStore.pendingArchiveProject?.slug == "busy-proj" && archStore.projects.contains { $0.slug == "busy-proj" }, "Archiving a project with tasks must prompt for confirmation first")
        archStore.archiveProject(slug: "busy-proj", title: "busy-proj", hasTasks: true, confirm: false)
        precondition(archStore.pendingArchiveProject == nil && !archStore.projects.contains { $0.slug == "busy-proj" } && archStore.tasks.isEmpty && archStore.lastArchivedProjectSlug == "busy-proj" && archStore.archivedProjectSeq == 2 && archStore.statusNote == "Archived busy-proj.", "Confirmed archiveProject must optimistically remove project and tasks")
        // #3815/#3819/#3820 Subagent waiting-for-input UI, needs_kind classification, counts, dock badge & notification dedup
        let subOwner = SubagentItem(["id": "task:3789", "kind": "child_task", "task_id": 3789, "name": "Needs owner", "status": "needs", "needs_kind": "owner", "needs_is_error": false, "why": "Need API key", "need": "Paste token", "human_required": true, "updated": 100])
        let subWork = SubagentItem(["id": "task:3790", "kind": "child_task", "task_id": 3790, "name": "Working", "status": "working", "updated": 200])
        let subErr = SubagentItem(["id": "task:3791", "kind": "child_task", "task_id": 3791, "name": "Errored", "status": "needs", "needs_kind": "error", "needs_is_error": true, "why": "Timeout", "updated": 300])
        let subParent = SubagentItem(["id": "task:3792", "kind": "child_task", "task_id": 3792, "name": "Parent wait", "status": "needs", "needs_kind": "parent", "why": "Waiting on lead", "updated": 400])
        let subHarness = SubagentItem(["id": "task:3793", "kind": "child_task", "task_id": 3793, "name": "Harness pause", "status": "needs", "needs_kind": "harness", "why": "Check failed", "updated": 500])
        let subDone = SubagentItem(["id": "task:3794", "kind": "child_task", "task_id": 3794, "name": "Done", "status": "done", "updated": 600])
        let subNoKind = SubagentItem(["id": "task:3795", "kind": "child_task", "task_id": 3795, "name": "Unlabeled pause", "status": "needs", "needs_kind": "", "human_required": false, "updated": 450])
        precondition(subOwner.isOwnerWaiting && !subOwner.isWorking && subOwner.humanRequired && subOwner.needsStatusLabel == "Waiting for your input", "Owner-waiting subagent classification")
        precondition(subParent.isParentWaiting && !subParent.isOwnerWaiting && subParent.needsStatusLabel == "Waiting on lead", "Parent-waiting subagent must not count as owner-waiting")
        precondition(!subNoKind.isOwnerWaiting, "Unlabeled non-human subagent pause must not count as owner-waiting")
        precondition(subHarness.isHarnessPaused && !subHarness.isOwnerWaiting && subHarness.needsStatusLabel == "Paused by check", "Harness-paused subagent must not count as owner-waiting")
        precondition(subErr.isError && !subErr.isOwnerWaiting && subErr.needsStatusLabel == "Stopped with error", "Error subagent classification")
        precondition(subWork.isWorking && subWork.statusSortRank == 1 && subOwner.statusSortRank == 0 && subErr.statusSortRank == 2 && subParent.statusSortRank == 3 && subHarness.statusSortRank == 3 && subDone.statusSortRank == 4, "Subagent statusSortRank contract")
        precondition(SubagentItem.sorted([subDone, subHarness, subParent, subErr, subWork, subOwner]).map(\.id) == ["task:3789", "task:3790", "task:3791", "task:3793", "task:3792", "task:3794"], "Subagent sorted order must prioritize owner-waiting then working then error then parent/harness then done")
        precondition(SubagentItem.resolveWaiting(id: "3789", in: [subWork, subOwner])?.id == "task:3789", "resolveWaiting must match numeric child task ID strings")
        let waitJSON = Data("""
        {
          "projects": [
            {"slug": "alpha", "title": "Alpha", "path": "/Users/you/alpha", "lead_agent_id": 10, "subagent_owner_waiting_count": 1}
          ],
          "tasks": [
            {"id": 100, "title": "Lead working", "status": "working", "project": "alpha", "agent_id": 10, "updated": 5000, "needs_kind": "", "subagent_owner_waiting_count": 1, "subagent_waiting_count": 2, "subagent_error_count": 0, "waiting_subagent_ids": ["3789"]},
            {"id": 101, "title": "Lead owner wait", "status": "needs", "project": "alpha", "agent_id": 10, "updated": 4000, "needs_kind": "owner", "subagent_owner_waiting_count": 1, "waiting_subagent_ids": ["3789"]},
            {"id": 102, "title": "Parent paused", "status": "needs", "project": "alpha", "agent_id": 10, "updated": 3000, "needs_kind": "parent"},
            {"id": 103, "title": "Harness paused", "status": "needs", "project": "alpha", "agent_id": 10, "updated": 2000, "needs_kind": "harness"},
            {"id": 104, "title": "Sec subagent", "status": "needs", "project": "alpha", "agent_id": 20, "updated": 6000, "needs_kind": "parent", "why": "Awaiting lead", "need": "Merge first"}
          ],
          "now": 7000
        }
        """.utf8)
        let waitParsed = IdeStore.parseDashboardState(data: waitJSON, prevTok: [:])!
        let waitProj = waitParsed.projects![0]
        precondition(waitProj.subagentOwnerWaitingCount == 1, "ProjectItem must parse subagent_owner_waiting_count")
        let wt100 = waitParsed.tasks!.first { $0.id == 100 }!
        let wt102 = waitParsed.tasks!.first { $0.id == 102 }!
        let wt103 = waitParsed.tasks!.first { $0.id == 103 }!
        precondition(wt100.subagentOwnerWaitingCount == 1 && wt100.subagentWaitingCount == 2 && wt100.waitingSubagentIds == ["3789"], "TaskItem must parse subagent waiting fields")
        precondition(wt100.countsAsWaiting && !wt102.countsAsWaiting && !wt103.countsAsWaiting, "Parent with owner-waiting subagent must count once; parent/harness pauses must not count as Waiting")
        precondition(CalmRailModel.rowMeta(for: wt100, now: 7000).rightText == "1 subagent waiting", "Home rowMeta for parent with waiting subagent must use plain literal copy")
        precondition(CalmRailModel.rowMeta(for: wt102, now: 7000).rightText == "Waiting on lead" && CalmRailModel.rowMeta(for: wt103, now: 7000).rightText == "Paused by check", "Non-owner pause rowMeta must use exact literal labels")
        let builtWaitProj = CalmRailModel.buildProjects(tasks: waitParsed.tasks!, projects: waitParsed.projects!)
        precondition(builtWaitProj.first { $0.slug == "alpha" }?.waitingCount == 2, "buildProjects waitingCount must count parent #100 (subagent waiting) once and #101 (owner waiting) once while excluding parent/harness pauses")
        let builtLead = CalmRailModel.buildProjectLead(slug: "alpha", allTasks: waitParsed.tasks!, projects: waitParsed.projects!)
        precondition(builtLead.secondarySubagents.first { $0.taskId == 104 }?.needsKind == "parent" && builtLead.secondarySubagents.first { $0.taskId == 104 }?.why == "Awaiting lead", "buildProjectLead must forward needsKind/why/need to secondary SubagentItems")
        precondition(IdeStore.totalOwnerWaitingBadgeCount(tasks: waitParsed.tasks!, approvalsCount: 1) == 4, "Dock badge must sum owner-waiting tasks (1) + subagentOwnerWaitingCount (2) + pending approvals (1)")
        var seenNotif = Set<String>()
        var seededNotif = false
        let seedBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: waitParsed.tasks!, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(seedBatch.isEmpty && seededNotif && seenNotif.contains("100:5000") && seenNotif.contains("101:4000"), "First notification sync must seed seen keys silently without spamming")
        var updatedWaitTasks = waitParsed.tasks!
        updatedWaitTasks[0].updated = 9999
        let freshBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: updatedWaitTasks, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(freshBatch.count == 1 && freshBatch[0].key == "100:9999" && freshBatch[0].subagentId == "3789", "Newly updated owner-waiting subagent must emit one notification keyed by taskId:updated")
        // #3878 Empty named project always resolves a composer target with isolated project:<slug> draft + project/folder payload
        let emptyProjs = [
            ProjectItem(slug: "empty-local", title: "Empty Local", path: "/Users/you/empty-local"),
            ProjectItem(slug: "empty-cloud", title: "Empty Cloud", path: "", vmPath: "/opt/empty-cloud"),
        ]
        let onlyOwner = [TaskItem(id: 8781, title: "Human todo", status: "open", project: "empty-local", need: "", updated: 5000, assignee: "owner")]
        let emptyTarget = CalmRailModel.emptyProjectComposerTarget(route: .project("empty-local"), overlayTaskId: nil, allTasks: onlyOwner, projects: emptyProjs)
        precondition(emptyTarget?.slug == "empty-local" && emptyTarget?.label == "empty-local" && emptyTarget?.folder == "/Users/you/empty-local" && emptyTarget?.draftKey == "project:empty-local", "Empty named project (or owner-only) must resolve EmptyProjectComposer target: \(String(describing: emptyTarget))")
        precondition(CalmRailModel.emptyProjectComposerTarget(route: .project("empty-local"), overlayTaskId: 8781, allTasks: onlyOwner, projects: emptyProjs) == nil, "Open task overlay must hide underlying empty-project composer")
        precondition(CalmRailModel.emptyProjectComposerTarget(route: .project("empty-local"), overlayTaskId: nil, allTasks: [TaskItem(id: 8782, title: "Live lead", status: "working", project: "empty-local", need: "", updated: 6000)], projects: emptyProjs) == nil, "Project with live lead agent must use standard session composer")
        precondition(CalmRailModel.emptyProjectComposerTarget(route: .project(""), overlayTaskId: nil, allTasks: [], projects: emptyProjs) == nil, "General non-named project must not match named emptyProjectComposerTarget")
        let emptyCloudBody = IdeStore.newSessionRequestBody(prompt: "Start cloud work", project: "empty-cloud", folder: "", provider: "claude", model: "", effort: "", mode: "build", onMac: false, workspaceTransferred: false, clientMsgId: "cid-878")
        precondition((emptyCloudBody["project"] as? String) == "empty-cloud" && (emptyCloudBody["folder"] as? String) == "" && (emptyCloudBody["edit_on_device"] as? Bool) == false, "Cloud-only empty project session start must preserve project slug")
        let emptyLocalBody = IdeStore.newSessionRequestBody(prompt: "Start local work", project: "empty-local", folder: "/Users/you/empty-local", provider: "claude", model: "", effort: "", mode: "build", onMac: true, workspaceTransferred: false, clientMsgId: "cid-879")
        precondition((emptyLocalBody["project"] as? String) == "empty-local" && (emptyLocalBody["folder"] as? String) == "/Users/you/empty-local" && (emptyLocalBody["edit_on_device"] as? Bool) == true, "Folder-backed empty project session start must pass project and folder")
        // #3874 Home Ready to review selection, formatting, cap, and global 1-click Mark all read
        let rNow: Int64 = 1_000_000
        let rTasks: [TaskItem] = [
            TaskItem(id: 8741, title: "[done] Ship auth fix", status: "done", project: "empty-local", need: "", updated: rNow - 120_000, reviewedAt: 0),
            TaskItem(id: 8742, title: "Already reviewed", status: "done", project: "empty-local", need: "", updated: rNow - 60_000, reviewedAt: rNow - 30_000),
            TaskItem(id: 8743, title: "Owner completed", status: "done", project: "empty-local", need: "", updated: rNow - 60_000, reviewedAt: 0, assignee: "owner"),
            TaskItem(id: 8744, title: "Index My Life (Incremental Sync)", status: "done", project: "", need: "", updated: rNow - 30_000, reviewedAt: 0),
            TaskItem(id: 8745, title: "Child subagent done", status: "done", project: "empty-local", need: "", updated: rNow - 10_000, parentTaskId: 8741, reviewedAt: 0),
            TaskItem(id: 8746, title: "Newest unread report", status: "done", project: "", need: "", updated: rNow - 60_000, reviewedAt: 0),
        ]
        let rList = CalmRailModel.homeReadyToReviewTasks(from: rTasks, projects: emptyProjs)
        precondition(CalmRailModel.homeReadyToReviewCap == 6 && rList.map(\.id) == [8746, 8741], "Ready to review must include only unread done non-subagent/non-bg/non-owner agent tasks sorted newest-first: \(rList.map(\.id))")
        let rRight = CalmRailModel.homeReadyToReviewRightText(for: rTasks[0], now: rNow, projects: emptyProjs)
        precondition(rRight == "empty-local, 2m" && !rRight.contains("·"), "Ready to review right text must show project label and relative time without middle dot: \(rRight)")
        let globalMarStore = IdeStore(defaults: defaults, startPolling: false)
        globalMarStore.now = rNow
        globalMarStore.projects = [ProjectItem(slug: "empty-local", title: "Empty Local", path: "/Users/you/empty-local", doneCount: 1, unreadDoneCount: 1)]
        globalMarStore.tasks = [rTasks[0], rTasks[5]]
        globalMarStore.markAllDoneTasksRead(nowMs: rNow + 1000)
        precondition(CalmRailModel.homeReadyToReviewTasks(from: globalMarStore.tasks, projects: globalMarStore.projects).isEmpty && globalMarStore.projects[0].unreadDoneCount == 0, "Global Mark all read from Home must clear all unread done tasks and project unreadDoneCount")
        // #3898 Stable sidebar ordering: shift ONLY on new task outcomes (then createdAt, then title/label)
        let orderJSON = Data("""
        {
          "projects": [
            {"slug": "proj-a", "title": "Proj A", "path": "/tmp/proj-a", "last_outcome_at": 1000, "created_at": 500},
            {"slug": "proj-b", "title": "Proj B", "path": "/tmp/proj-b", "last_outcome_at": 5000, "created_at": 100}
          ],
          "tasks": [
            {"id": 9101, "title": "Wait no outcome", "status": "needs", "project": "proj-a", "agent_id": 1, "updated": 99999, "at": 500},
            {"id": 9102, "title": "Done old outcome", "status": "done", "project": "proj-b", "agent_id": 2, "updated": 2000, "at": 100, "outcome_at": 5000}
          ],
          "now": 100000
        }
        """.utf8)
        let orderParsed = IdeStore.parseDashboardState(data: orderJSON, prevTok: [:])!
        precondition(orderParsed.projects![0].lastOutcomeAt == 1000 && orderParsed.projects![0].createdAt == 500 && orderParsed.tasks![1].outcomeAt == 5000 && orderParsed.tasks![1].at == 100, "parseDashboardState must parse last_outcome_at, created_at, outcome_at, and at")
        let stableProjs = CalmRailModel.buildProjects(tasks: orderParsed.tasks!, projects: orderParsed.projects!)
        precondition(stableProjs.map(\.slug) == ["proj-b", "proj-a"], "buildProjects must sort by (-lastOutcomeAt, -createdAt, label) and ignore volatile waiting/active/updated")
        let stableAgents = CalmRailModel.buildProjectAgents(orderParsed.tasks!, projects: orderParsed.projects!).agents
        precondition(stableAgents.map(\.representative.id) == [9102, 9101], "buildProjectAgents must sort by (-lastOutcomeAt, -createdAt, title) and ignore volatile waiting/working/updated")
        let fallbackDone = TaskItem(id: 9103, title: "Done fallback", status: "done", project: "proj-a", need: "", updated: 4000, completedAt: 3200)
        precondition(fallbackDone.effectiveOutcomeAt == 3200, "effectiveOutcomeAt must fall back to completedAt when status is done and outcomeAt is 0")
        // #3906 Transfer to Hive must NOT appear on Hive-managed sessions
        let hiveWorker = TaskItem(id: 9201, title: "Worker", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 50, agentRole: "worker", sessionIsExternal: true)
        let hiveSub = TaskItem(id: 9202, title: "Sub", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 51, agentRole: "subagent", sessionIsExternal: true)
        let hiveOrch = TaskItem(id: 9203, title: "Orch", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 52, agentRole: "orchestrator", sessionIsExternal: true)
        let hiveBound = TaskItem(id: 9204, title: "Bound", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 53, agentRole: "external", sessionIsExternal: false)
        let trueExt = TaskItem(id: 9205, title: "Ext", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 54, agentRole: "external", sessionIsExternal: true)
        let unboundExt = TaskItem(id: 9206, title: "Unbound", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 0, agentRole: "external")
        precondition(!hiveWorker.isExternalSession && !hiveSub.isExternalSession && !hiveOrch.isExternalSession && !hiveBound.isExternalSession, "Hive-managed sessions must never report isExternalSession == true")
        precondition(CalmRailModel.transferButtonLabel(for: hiveWorker) == nil && CalmRailModel.transferButtonLabel(for: hiveBound) == nil, "Transfer to Hive must be hidden on Hive-managed sessions")
        precondition(trueExt.isExternalSession && unboundExt.isExternalSession && CalmRailModel.transferButtonLabel(for: trueExt) == "Transfer to Hive", "Genuine external sessions must keep Transfer to Hive")
        // #3931 Optimistic read guard must reconcile BOTH tasks and projects[i].unreadDoneCount across stale polls
        let readSyncStore = IdeStore(defaults: defaults, startPolling: false)
        readSyncStore.now = 10_000
        readSyncStore.projects = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 1, unreadDoneCount: 1)]
        readSyncStore.tasks = [TaskItem(id: 9301, title: "Done task", status: "done", project: "/Users/you/hive", need: "", updated: 5_000, reviewedAt: 0)]
        readSyncStore.markPanelTaskReadImmediately(9301, persist: false, nowMs: 10_000)
        precondition(readSyncStore.projects[0].unreadDoneCount == 0 && !IdeStore.isPanelTaskUnread(readSyncStore.tasks[0]), "markPanelTaskReadImmediately must clear project unreadDoneCount immediately")
        var staleTasks1 = [TaskItem(id: 9301, title: "Done task", status: "done", project: "/Users/you/hive", need: "", updated: 5_000, reviewedAt: 0)]
        var staleProjs1 = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 1, unreadDoneCount: 1)]
        readSyncStore.applyOptimisticReadState(to: &staleTasks1, projects: &staleProjs1, nowMs: 13_000)
        precondition(!IdeStore.isPanelTaskUnread(staleTasks1[0]) && staleProjs1[0].unreadDoneCount == 0, "Stale poll after markPanelTaskReadImmediately must keep task read and unreadDoneCount == 0")
        let marSyncStore = IdeStore(defaults: defaults, startPolling: false)
        marSyncStore.now = 20_000
        marSyncStore.projects = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 2)]
        marSyncStore.tasks = [
            TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 0),
            TaskItem(id: 9303, title: "Done B", status: "done", project: "hive", need: "", updated: 16_000, reviewedAt: 0),
        ]
        marSyncStore.markAllDoneTasksRead(projectSlug: "hive", nowMs: 20_000)
        var staleTasks2 = [
            TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 0),
            TaskItem(id: 9303, title: "Done B", status: "done", project: "hive", need: "", updated: 16_000, reviewedAt: 0),
        ]
        var staleProjs2 = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 2)]
        marSyncStore.applyOptimisticReadState(to: &staleTasks2, projects: &staleProjs2, nowMs: 23_000)
        precondition(staleTasks2.allSatisfy { !IdeStore.isPanelTaskUnread($0) } && staleProjs2[0].unreadDoneCount == 0, "Stale poll after markAllDoneTasksRead must keep tasks read and unreadDoneCount == 0")
        marSyncStore.recordOptimisticUnread(9302, nowMs: 24_000)
        var staleReadTasks = [TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 15_000)]
        var staleReadProjs = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 0)]
        marSyncStore.applyOptimisticReadState(to: &staleReadTasks, projects: &staleReadProjs, nowMs: 25_000)
        precondition(IdeStore.isPanelTaskUnread(staleReadTasks[0]) && staleReadProjs[0].unreadDoneCount == 1, "recordOptimisticUnread must survive stale read snapshot and restore unreadDoneCount == 1")
        let _ = LazyCard { EmptyView() }
        let _ = Spinner()
        print("PASS: all Mac HiveIDE unit tests (including #1814-#1820, #2617 Focus layout + honest timing + personal split, #2874 Structured Multi-Field Review, #2878 Calm Rail v5, #2880 fast-typing burst coalescing, #2883 per-task inline decision isolation, #2884 append-only outcome revision switcher + never-override-while-viewing, #3462/#3473-#3478 Right Panel + File Auto-Linking + Projects/Sessions + Machine Browser, #3596 Perf & Virtualization, #3670 Clean Logs Filtering, #3672 Live Transfer Progress, #3675 Collapsible File Tree, #3710 Mark All Read, #3711 Unified Project Naming, #3717/#3718 Life Coach Removal, #3741 Sidebar/Header Runtime Parity, #3874 Home Ready to Review, #3878 Empty Project Composer, waiting_on Up next, external provider/effort inference, clarify scoping, instant click-in read, consolidated Home Agents + unread counts, instant optimistic Home sessions, InfluenceDisclosureView bi-directional links, single-surface approval dedup, mixed external/checklist sidebar visibility, and AntigravityBridge SQLite/AX/dirty-inbox delivery)")
    }
}
SWIFT
grep -q 'resolveDisplay' automation/desktop/mac/Chat.swift && grep -q 'openHiveTarget(info.target)' automation/desktop/mac/Chat.swift && grep -q 'expandedIds' automation/desktop/mac/Chat.swift || { echo "FAIL: InfluenceDisclosureView must resolve full titles, expand inline, and link via openHiveTarget" >&2; exit 1; }
grep -q 'Window("Hive", id: "main")' automation/desktop/mac/HiveIDE.swift && ! grep -q 'WindowGroup("Hive"' automation/desktop/mac/HiveIDE.swift && grep -q 'setActivationPolicy(.accessory)' automation/desktop/mac/HiveIDE.swift && grep -q 'setActivationPolicy(.regular)' automation/desktop/mac/HiveIDE.swift && grep -q 'didExitFullScreenNotification' automation/desktop/mac/HiveIDE.swift || { echo "FAIL: HiveIDEApp must be a single-window app that drops to .accessory on Cmd+Q/close (exiting fullscreen cleanly first) and restores .regular before showing" >&2; exit 1; }
grep -q 'Index My Life' automation/desktop/mac/Pages.swift && grep -q 'Start indexing' automation/desktop/mac/Pages.swift && ! grep -q 'Deep (~3–6 hr)' automation/desktop/mac/Pages.swift && ! grep -q '10,000×' automation/desktop/mac/Pages.swift && ! grep -q 'CoALA/Letta' automation/desktop/mac/Pages.swift || { echo "FAIL: Index My Life must use a single clean start action without depth tiers or boilerplate KB subtitles" >&2; exit 1; }
! grep -q '\.sheet(' automation/desktop/mac/*.swift || { echo "FAIL: All Hive Desktop modals must use click-outside dismissible overlays (ModalBackdrop), never .sheet()" >&2; exit 1; }
! grep -q '\.scrollPosition(' automation/desktop/mac/Chat.swift || { echo "FAIL: ChatView must not use .scrollPosition(anchor: .top) which causes scroll bounce on macOS 15+" >&2; exit 1; }
! grep -q 'loadHTMLString(' automation/desktop/mac/Workspace.swift || { echo "FAIL: TaskDashboard must serve HTML via WKURLSchemeHandler (__doc/) instead of loadHTMLString which hangs >2MB on macOS WebKit" >&2; exit 1; }
! awk '/struct SubagentHistoryBody:/,/struct SubagentHistorySheet:/' automation/desktop/mac/Workspace.swift | grep -q 'LazyVStack' || { echo "FAIL: SubagentHistoryBody must use eager VStack (never LazyVStack + scrollTo which renders blank on macOS SwiftUI)" >&2; exit 1; }
grep -q 'TaskDashboard.cachedHTML(' automation/desktop/mac/Workspace.swift && grep -q 'TaskDashboard.storeCachedHTML(' automation/desktop/mac/Workspace.swift && grep -q 'coordinator.cancel()' automation/desktop/mac/Workspace.swift || { echo "FAIL: TaskDashboard HTML cache or clean dismantle cancellation guard failed" >&2; exit 1; }
! grep -q 'tabButton("Rules"' automation/desktop/mac/HiveIDE.swift || { echo "FAIL: TopBar must not duplicate top-level Rules tab alongside Knowledge Base" >&2; exit 1; }
grep -q 'Text("⌘E")' automation/desktop/mac/Chat.swift && grep -q 'class QuoteFloatingPanel' automation/desktop/mac/Chat.swift && ! grep -rnE '\.keyboardShortcut\("[^"]+",\s*modifiers:\s*\[\]\)' automation/desktop/mac/*.swift && grep -q 'Text("⌘L")' automation/desktop/mac/TaskOutcomes.swift && grep -q '\.keyboardShortcut("l", modifiers: \.command)' automation/desktop/mac/TaskOutcomes.swift && ! grep -q 'Text("⌘R")' automation/desktop/mac/TaskOutcomes.swift && grep -q 'associatedTask: item' automation/desktop/mac/TaskDetailOverlay.swift || { echo "FAIL: Mac shortcuts (⌘E Quote, ⌘L Listen, zero bare shortcuts) or task-composer auto-association (#3361) guard failed" >&2; exit 1; }
grep -q 'unreadCount + activeCount' automation/desktop/mac/Workspace.swift && grep -q 'markPanelTaskReadImmediately' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: Tasks tab badge or instant-read lock missing" >&2; exit 1; }
! grep -q 'Pasted · Copied' automation/desktop/mac/VoiceEngine.swift || { echo "FAIL: Voice toast must not use middle-dot separator" >&2; exit 1; }
grep -q 'openOrchestrator' automation/desktop/mac/CalmRailV5.swift && grep -q 'alwaysOnAgent(String)' automation/desktop/mac/CalmRailV5.swift && grep -q 'openAlwaysOnAgent' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: All Always-On agents must navigate consistently to full-page views" >&2; exit 1; }
! grep -q 'open -g -n ' automation/desktop/package.sh || { echo "FAIL: package.sh must never spawn duplicate Hive instances with open -n" >&2; exit 1; }
! grep -q 'Reinstall' automation/desktop/mac/Pages.swift && ! grep -q 'Button("Install") { s.installMacApp()' automation/desktop/mac/Pages.swift && grep -q 'New version available' automation/desktop/mac/Pages.swift && grep -q 'Install Update' automation/desktop/mac/Pages.swift && grep -q 'Restart Hive' automation/desktop/mac/Pages.swift && [ "$(grep -rn 'JSONSerialization\.data(withJSONObject:' automation/desktop/mac/*.swift | grep -v 'Models\.swift:' | wc -l | tr -d ' ')" = "0" ] && grep -q 'installTap(onBus: 0, bufferSize: 1024, format: nil)' automation/desktop/mac/VoiceEngine.swift && ! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' automation/desktop/mac/RuntimeSync.swift | grep -qE 'quitCompletely|NSApp\.terminate') || { echo "FAIL: Settings update separation, safe JSON guard, or wake-word tap guard failed" >&2; exit 1; }
grep -q 'Draft saved' automation/desktop/mac/Composer.swift && grep -q 'flushAllDraftsSynchronously' automation/desktop/mac/RuntimeSync.swift || { echo "FAIL: Composer must guarantee and display Draft saved persistence across updates" >&2; exit 1; }
grep -q 'exportHiveSetup' automation/desktop/mac/Pages.swift && grep -q 'handoffSession' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: Setup Export/Import and Mac/VM handoff controls must be wired in Mac UI" >&2; exit 1; }
grep -q 'seg("Your Apps"' automation/desktop/mac/Pages.swift && ! grep -q 'Button("Tweak with Agent")' automation/desktop/mac/Pages.swift && ! grep -q 'seg("Meta Extensions"' automation/desktop/mac/Pages.swift || { echo "FAIL: AppsPage must unify into Your Apps + Discover without first-layer Tweak with Agent or Meta Extensions tabs" >&2; exit 1; }
grep -q 'pendingAttachments: \[PendingAttachmentItem\]' automation/desktop/mac/Composer.swift && grep -q 'resolve-event' automation/desktop/mac/RuntimeSync.swift || { echo "FAIL: Multi-image FIFO attachment queue and generalized approval resolve-event must be wired in Mac app" >&2; exit 1; }
! grep -q 'Text("← Hive")' automation/desktop/mac/HiveIDE.swift && ! grep -q 'readUnreadAloud()' automation/desktop/mac/Workspace.swift || { echo "FAIL: Single back-arrow nav, single Listen button, missing in Mac app" >&2; exit 1; }
grep -q 'class MacTtsPlaybackDelegate' automation/desktop/mac/RuntimeSync.swift && grep -q 'stopReadAloud()' automation/desktop/mac/CalmRailV5.swift && grep -q 'Read aloud voice (Kokoro TTS)' automation/desktop/mac/Pages.swift && grep -q 'pendingTtsDownload' automation/desktop/mac/HiveIDE.swift && grep -q 'queueSubmit' automation/desktop/mac/Composer.swift && grep -q 'queuedMessages' automation/desktop/mac/IdeStore.swift && grep -q 'Reconnect to Cloud VM' automation/desktop/mac/HiveIDE.swift && grep -q 'retryConnection()' automation/desktop/mac/HiveIDE.swift && grep -q 'Reconnect to Cloud VM' automation/desktop/windows/HiveIDE.Pages.cs && grep -q 'if item.status != "dropped"' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'Keep unread' automation/desktop/mac/TaskOutcomes.swift && grep -q 'Mark unread' automation/desktop/mac/TaskOutcomes.swift && grep -q 'inferredProvider' automation/desktop/mac/Composer.swift && grep -q '"waiting_on"' automation/desktop/mac/IdeStore.swift || { echo "FAIL: Mac UI/TTS/retire/provider/waiting_on/instant-read guards missing" >&2; exit 1; }
! grep -q 'ForEach(s\.approvals)' automation/desktop/mac/Pages.swift && ! grep -q 'struct WorkspaceDecision:' automation/desktop/mac/Workspace.swift && grep -q 'of \\(items.count) approvals' automation/desktop/mac/ApprovalsHUD.swift || { echo "FAIL: Mac must render approvals only in floating ApprovalHUD (never duplicated on Home or dead WorkspaceDecision)" >&2; exit 1; }
! grep -q 'Text("Live App")' automation/desktop/mac/TaskOutcomes.swift && ! grep -q 'Live App' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'Live App' automation/desktop/mac/TaskDetailOverlay.swift && ! grep -q 'OverflowMenuButton' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'Open Folder' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'Tasks (\\(sessTasks.count))' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'New Session' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'newSessionCanvas' automation/desktop/mac/CalmRailPages.swift && grep -q 'case .agent(' automation/desktop/mac/CalmRailV5.swift && grep -q 'sessionLevel: true' automation/desktop/mac/CalmRailV5.swift && grep -q 'CalmRailRightPanel' automation/desktop/mac/CalmRailV5.swift && grep -q 'SubagentHistoryBody' automation/desktop/mac/CalmRailRightPanel.swift && grep -q 'ProjectBrowserPanel' automation/desktop/mac/ProjectBrowserPanel.swift && grep -q 'Projects (' automation/desktop/mac/CalmRailV5.swift && grep -q 'Sessions (' automation/desktop/mac/CalmRailV5.swift && grep -q '\.contextMenu' automation/desktop/mac/CalmRailV5.swift && grep -q 'sessionComposerTask' automation/desktop/mac/CalmRailV5.swift && grep -q 'TaskStatusIcon' automation/desktop/mac/CalmRailV5.swift && grep -q 'shouldAutoMarkReadOnLeave' automation/desktop/mac/CalmRailV5.swift && grep -q 't.status != "working", t.pendingInboxCount > 0' automation/desktop/mac/Composer.swift && grep -q 'FileViewerPanel.shared.open' automation/desktop/mac/IdeStoreActions.swift && grep -q 'final class FileViewerPanel' automation/desktop/mac/FileViewer.swift && grep -q 'url.path.hasPrefix("/api/files/")' automation/desktop/mac/Workspace.swift || { echo "FAIL: Mac Project->Agent->Task hierarchy, Right Panel, removed Live App/Open Folder/OverflowMenu/New Session, Projects|Sessions toggle, contextMenu, or /api/files/ iframe support guard failed" >&2; exit 1; }
[ ! -f automation/desktop/mac/FocusViews.swift ] && [ ! -f product-design/web/focus.js ] && ! grep -qE 'Classic layout|Switch to Classic|FocusLayoutToggle|FocusHomeView|CalmRailLayoutSettingRow|hive\.ui\.calmRailV5|hive\.focusLayout|toggleCalmRailV5|layout-toggle' automation/desktop/mac/*.swift product-design/web/index.html product-design/web/panels.js product-design/web/calm-rail-v5.js || { echo "FAIL: Single unified interface guard (R462 — zero Classic/Focus toggles) guard failed" >&2; exit 1; }
grep -q 'rendersDecisionInline' automation/desktop/mac/Composer.swift && grep -q 'ComposerDecisionCard(task: dec, selection: \$s.selectedClarifyOption, inline: true)' automation/desktop/mac/TaskOutcomes.swift && grep -q 'ComposerDecisionCard(task: dec, selection: \$s.selectedClarifyOption, inline: true)' automation/desktop/mac/Workspace.swift && grep -q 'scrollProxy.scrollTo("inline-decision"' automation/desktop/mac/TaskOutcomes.swift && grep -q 'Self.inlineDecision(for: item' automation/desktop/mac/TaskOutcomes.swift || { echo "FAIL: Inline scroll-integrated decision card or per-task outcome isolation guard failed" >&2; exit 1; }
! grep -qE '"(sparkles|wand\.and\.stars)"' automation/desktop/mac/*.swift automation/phone/ios/ui/App.swift || { echo "FAIL: Mac/iOS UI must use literal SF Symbols, never sparkles or wand.and.stars (R445)" >&2; exit 1; }
! grep -qE '(active|on|selected) \? \.semibold : \.(medium|regular)' automation/desktop/mac/DesignSystem.swift || { echo "FAIL: Selectable tabs, pills, and rows must keep constant font weight on selection (R446)" >&2; exit 1; }
! grep -q 'Up next ·' automation/desktop/mac/TaskOutcomes.swift && ! grep -q 'Tag(text: "Ready for you"' automation/desktop/mac/ApprovalsHUD.swift && grep -q 'metaFont' automation/desktop/mac/DesignSystem.swift && grep -q 'bodyFont' automation/desktop/mac/DesignSystem.swift && grep -q 'subheadFont' automation/desktop/mac/DesignSystem.swift && grep -q 'titleFont' automation/desktop/mac/DesignSystem.swift || { echo "FAIL: Deslop guards failed (Up next middle dot, Ready for you pill, or 4-step Inter scale in DesignSystem.swift)" >&2; exit 1; }
grep -q 'resolveDisplayedRevision' automation/desktop/mac/TaskOutcomes.swift && grep -q 'New update available' automation/desktop/mac/TaskOutcomes.swift && grep -q 'View latest' automation/desktop/mac/TaskOutcomes.swift && grep -q 'outcome/view?rev=' automation/desktop/mac/TaskOutcomes.swift && ! grep -qE 'isOn \? \.semibold : \.(medium|regular)' automation/desktop/mac/TaskOutcomes.swift || { echo "FAIL: #2884 outcome revision switcher or constant-weight pill guard failed" >&2; exit 1; }
grep -q 'CalmRailV5RootView' automation/desktop/mac/HiveIDE.swift && grep -q 'buildProjectAgents' automation/desktop/mac/CalmRailV5.swift && grep -q 'stableSessionTitle' automation/desktop/mac/CalmRailV5.swift && grep -q 'Transfer to Hive' automation/desktop/mac/CalmRailV5.swift && ! grep -q 'Resume in External' automation/desktop/mac/CalmRailV5.swift && grep -q 'sessionRuntimeStatus' automation/desktop/mac/CalmRailV5.swift && grep -q '/api/sessions/' automation/desktop/mac/CalmRailV5.swift && grep -q 'StructuredReviewCard' automation/desktop/mac/TaskOutcomes.swift && grep -q 'Approve defaults' automation/desktop/mac/StructuredReview.swift && grep -q 'Submit choices' automation/desktop/mac/StructuredReview.swift && grep -q '/api/tasks/' automation/desktop/mac/StructuredReview.swift && grep -q 'ImageLightboxMath' automation/desktop/mac/ImageLightbox.swift && grep -q 'RichOutcomeView(markdown: e.text' automation/desktop/mac/Chat.swift && ! grep -q '·' automation/desktop/mac/CalmRailV5.swift && ! grep -q '·' automation/desktop/mac/CalmRailRightPanel.swift && ! grep -q '·' automation/desktop/mac/ProjectBrowserPanel.swift && ! grep -q '·' automation/desktop/mac/StructuredReview.swift && ! grep -q '·' automation/desktop/mac/ImageLightbox.swift && ! grep -qE 'repeatForever|scaleEffect|(active|on|selected|isOn) \? \.semibold : \.(medium|regular)' automation/desktop/mac/CalmRailV5.swift automation/desktop/mac/CalmRailRightPanel.swift automation/desktop/mac/ProjectBrowserPanel.swift automation/desktop/mac/StructuredReview.swift automation/desktop/mac/ImageLightbox.swift || { echo "FAIL: Unified Calm Rail, ImageLightbox, or Structured Review deslop/wiring guard failed" >&2; exit 1; }
grep -q 'struct LazyCard' automation/desktop/mac/DesignSystem.swift && grep -q 'CAShapeLayer' automation/desktop/mac/DesignSystem.swift && ! grep -q 'NSProgressIndicator' automation/desktop/mac/DesignSystem.swift && grep -q 'taskVisibleLimit' automation/desktop/mac/CalmRailV5.swift && grep -q 'LazyCard' automation/desktop/mac/CalmRailV5.swift && grep -q 'LazyVStack' automation/desktop/mac/CalmRailV5.swift && grep -q 'parseDashboardState' automation/desktop/mac/IdeStore.swift && ! awk '/var leftRail:/,/func sidebarSegment/' automation/desktop/mac/CalmRailV5.swift | grep -q 'buildProjectLead' || { echo "FAIL: #3596 Perf & Virtualization guards (LazyCard, CAShapeLayer spinner, taskVisibleLimit, LazyVStack, background parseDashboardState, zero sidebar buildProjectLead) failed" >&2; exit 1; }
grep -q 'session_is_external' automation/desktop/mac/IdeStoreParse.swift && grep -q 'execution_target' automation/desktop/mac/IdeStoreParse.swift && grep -q 'tasks: repPool' automation/desktop/mac/CalmRailLead.swift && grep -q 'markAllDoneTasksRead' automation/desktop/mac/IdeStoreActions.swift && grep -q '/api/tasks/mark-all-read' automation/desktop/mac/IdeStoreActions.swift && grep -q 'Mark all read' automation/desktop/mac/CalmRailV5.swift && grep -q 'ProjectFileTreeBuilder' automation/desktop/mac/CalmRailRightPanel.swift && grep -q 'transferStageText' automation/desktop/mac/CalmRailV5.swift && grep -q 'Transferring to Cloud…' automation/desktop/mac/CalmRailV5.swift && grep -q 'visibleRows(' automation/desktop/mac/Chat.swift && grep -q 'Text("Your tasks")' automation/desktop/mac/CalmRailV5.swift && grep -q 'Read aloud voice (Kokoro TTS)' automation/desktop/mac/Pages.swift || { echo "FAIL: #3670/#3672/#3675/#3710/#3711/#3717/#3741 static guards failed" >&2; exit 1; }
grep -q 'projectPath: p.path' automation/desktop/mac/CalmRailV5.swift && grep -q 'if !isStandaloneSession && !projectSlug.isEmpty' automation/desktop/mac/CalmRailV5.swift && grep -q 'Label("Open project", systemImage: "folder")' automation/desktop/mac/CalmRailV5.swift && grep -q 'Label("Copy folder path", systemImage: "doc.on.doc")' automation/desktop/mac/CalmRailV5.swift && grep -q 'Label("Archive project…", systemImage: "archivebox")' automation/desktop/mac/CalmRailV5.swift && grep -q 'projItem?.status.lowercased() == "archived"' automation/desktop/mac/CalmRailLead.swift && grep -q 'if trimmed.contains("/") || trimmed.contains("\\\\") { return c }' automation/desktop/mac/CalmRailLead.swift && grep -q 'func archiveProject(' automation/desktop/mac/IdeStoreActions.swift && grep -q '/api/projects/\\(enc)/archive' automation/desktop/mac/IdeStoreActions.swift && grep -q 'pendingArchiveProject' automation/desktop/mac/HiveIDE.swift || { echo "FAIL: #3795/#3796 Mac sidebar context menu, archived project filter, or archiveProject wiring guard failed" >&2; exit 1; }
! awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -qE '"Active tasks"|"Your tasks"|openOwnerTasks|showAllActive|addingOwner|ownerDraft' && awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -q '"Waiting on you"' && awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -q 'HomeComposer(s: s)' && ! grep -qE '\b(showAllActive|addingOwner|ownerDraft)\b' automation/desktop/mac/CalmRailV5.swift && grep -q 'allTasks.filter { \$0.countsAsWaiting && !\$0.isSubagentTask && !CalmRailModel.isSecondaryProjectSubagent(\$0, projects: s.projects) && !\$0.isOwnerTask }' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: #3803/#3820 Mac homeCanvas must omit Active tasks and Your tasks while keeping Waiting on you, HomeComposer, and owner-waiting Home sidebar badge" >&2; exit 1; }
awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'if !isNamedProjectLead {' && ! awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'headerTitle' && awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'Text(agentTitle).font(Ink.titleFont)' && ! awk '/\} else if isNamedProjectLead \{/,/\} else \{/' automation/desktop/mac/CalmRailV5.swift | grep -qE 'Ink\.titleFont|"Lead agent"' && awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'Text("Mark all read")' && awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'taskFilterTabs(' && awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'quietFilterTab(' && ! awk '/func agentSessionBody\(/,/func taskCanvas\(/' automation/desktop/mac/CalmRailV5.swift | grep -q 'filterPill("Done (' && grep -q 'taskDetailDraftKey' automation/desktop/mac/TaskDetailOverlay.swift && grep -q 'TaskStatusIcon(task: item)' automation/desktop/mac/TaskDetailOverlay.swift || { echo "FAIL: #3816/#3818/#3855/#3860/#3861 Mac project header, Mark all read, minimal filter bar, draft isolation, or distinct status icon guard failed" >&2; exit 1; }
grep -q 'targetTask?.isExternalSession == true && targetTask?.executionTarget != "vm"' automation/desktop/mac/IdeStore.swift && grep -q 'rawLocalRows.count > 250' automation/desktop/mac/IdeStore.swift && grep -q 'rawLocalActive = false; rawLocalRows = \[\]; rawLocalOffset = 0; serverOverlayRows = \[\]; serverOverlayAfter = 0' automation/desktop/mac/IdeStore.swift || { echo "FAIL: #3815 transferred Cloud session Logs fix guard failed" >&2; exit 1; }
grep -q 'if item.isExternalSession' automation/desktop/mac/CalmRailV5.swift && grep -q 'runTransfer(item)' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: #3819 context-menu Hand off to Cloud VM must route external sessions through transferSession" >&2; exit 1; }
grep -q 'subagent_owner_waiting_count' automation/desktop/mac/IdeStoreParse.swift && grep -q 'waiting_subagent_ids' automation/desktop/mac/IdeStoreParse.swift && grep -q 'needs_kind' automation/desktop/mac/Models.swift && grep -q 'Waiting on lead' automation/desktop/mac/Models.swift && grep -q 'Paused by check' automation/desktop/mac/Models.swift && grep -q 'Stopped with error' automation/desktop/mac/Models.swift && grep -q 'Open subagent' automation/desktop/mac/CalmRailV5.swift && grep -q 'Send reply' automation/desktop/mac/Workspace.swift && grep -q 'Retry subagent' automation/desktop/mac/Workspace.swift && grep -q 'Dismiss' automation/desktop/mac/Workspace.swift && grep -q 'import UserNotifications' automation/desktop/mac/HiveIDE.swift && grep -q 'dockTile.badgeLabel' automation/desktop/mac/IdeStore.swift && grep -q 'UNUserNotificationCenter' automation/desktop/mac/IdeStore.swift && grep -q 'func replyToSubagent(' automation/desktop/mac/IdeStoreActions.swift && grep -q 'func retrySubagent(' automation/desktop/mac/IdeStoreActions.swift && grep -q 'func dismissSubagent(' automation/desktop/mac/IdeStoreActions.swift && grep -q 'hiveNeedsKindLabel' automation/desktop/mac/Chat.swift && grep -q 'Waiting (\\(ownerWaitingSubs.count))' automation/desktop/mac/CalmRailRightPanel.swift || { echo "FAIL: #3820 subagent waiting UI, inline reply/retry/dismiss, dock badge, or macOS notifications guard failed" >&2; exit 1; }
grep -q 'emptyProjectComposerTarget' automation/desktop/mac/CalmRailV5.swift && grep -q 'EmptyProjectComposer(' automation/desktop/mac/CalmRailV5.swift && grep -q 'project:\\(clean)' automation/desktop/mac/CalmRailV5.swift && grep -q 'struct EmptyProjectComposer: View' automation/desktop/mac/CalmRailPages.swift && grep -q 'forceNewSession: true' automation/desktop/mac/CalmRailPages.swift && awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -q '"Ready to review"' && awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -q '"Mark all read"' && awk '/var homeCanvas:/,/func viewCanvas/' automation/desktop/mac/CalmRailPages.swift | grep -q 'Show all \\(readyToReview.count)' && ! grep -q '·' automation/desktop/mac/CalmRailPages.swift || { echo "FAIL: #3874/#3878 Home Ready to review or EmptyProjectComposer Mac guard failed" >&2; exit 1; }
# #3897, #3898, #3900, #3905, #3906 Mac guards
grep -qF 'return ("\(unreadDone)", Ink.good, false, true)' automation/desktop/mac/CalmRailLead.swift && ! grep -qF 'fallback: fb' automation/desktop/mac/CalmRailV5.swift && ! grep -qF 'if done > 0 {' automation/desktop/mac/CalmRailLead.swift || { echo "FAIL: #3897/R562 sidebar must show only waiting or unread count, never total done or ago fallback" >&2; exit 1; }
grep -qF 'var outcomeAt: Int64 = 0' automation/desktop/mac/Models.swift && grep -qF 'var effectiveOutcomeAt: Int64' automation/desktop/mac/Models.swift && grep -qF 'last_outcome_at' automation/desktop/mac/IdeStoreParse.swift && grep -qF 'outcome_at' automation/desktop/mac/IdeStoreParse.swift && grep -qF '(-$0.lastOutcomeAt, -$0.createdAt, $0.label.lowercased())' automation/desktop/mac/CalmRailLead.swift && grep -qF '(-$0.lastOutcomeAt, -$0.createdAt, $0.title.lowercased())' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: #3898 stable outcome-based sidebar ordering guard failed" >&2; exit 1; }
grep -qF 'hive.taskFilterByScope' automation/desktop/mac/CalmRailLead.swift && grep -qF 'Not started (\(notStarted))' automation/desktop/mac/CalmRailLead.swift && grep -qF 'In progress (\(inProgress))' automation/desktop/mac/CalmRailLead.swift && grep -qF 'Unread (\(unread))' automation/desktop/mac/CalmRailLead.swift && grep -qF 'Done (\(done))' automation/desktop/mac/CalmRailLead.swift && grep -qF 'savedTaskFilter(for:' automation/desktop/mac/CalmRailV5.swift && grep -qF 'saveTaskFilter(' automation/desktop/mac/CalmRailV5.swift && ! grep -qF 'taskFilterTabs(total:' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: #3900 4-tab filter model or persistence guard failed" >&2; exit 1; }
grep -qF 'func resumePausedSubagents(' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'subagents/resume-paused' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'func dismissPausedSubagents(' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'subagents/dismiss-paused' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'Resume paused (\(pausedSubs.count))' automation/desktop/mac/CalmRailRightPanel.swift && grep -qF 'Dismiss paused' automation/desktop/mac/CalmRailRightPanel.swift && grep -qF 'Text("Resume")' automation/desktop/mac/CalmRailRightPanel.swift && grep -qF 'Text("Dismiss")' automation/desktop/mac/CalmRailRightPanel.swift || { echo "FAIL: #3905 subagent resume/dismiss controls guard failed" >&2; exit 1; }
grep -qF '["worker", "subagent", "orchestrator"].contains(agentRole)' automation/desktop/mac/Models.swift && grep -qF 'agentId > 0 && !sessionIsExternal' automation/desktop/mac/Models.swift || { echo "FAIL: #3906 isExternalSession Transfer to Hive guard failed" >&2; exit 1; }
grep -qF 'if route == .home {' automation/desktop/mac/CalmRailV5.swift && grep -qF 'route = .agent("t:\(tid)", tid); agentTab = .tasks; agentTaskFilter = "in_progress"' automation/desktop/mac/CalmRailV5.swift && ! grep -qF '0xEAB354' automation/desktop/mac/DesignSystem.swift || { echo "FAIL: #3918 Home full-page nav or no-yellow DesignSystem guard failed" >&2; exit 1; }
grep -qF 'optimisticProjectReadAllAt' automation/desktop/mac/IdeStore.swift && grep -qF 'applyOptimisticReadState(to: &nextTasks, projects: &nextProjects)' automation/desktop/mac/IdeStore.swift && grep -qF 'optimisticProjectReadAllAt' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'c.hasView = false' automation/desktop/mac/TaskOutcomes.swift && ! grep -qF 'Open Workspace view' product-design/web/calm-rail-v5-right-panel.js || { echo "FAIL: #3931 unread sync or #3927 Workspace UI cleanup guard failed" >&2; exit 1; }
grep -qF 'optimisticClearedWaiting' automation/desktop/mac/IdeStore.swift && grep -qF 'if pollingState { stateRefreshQueued = true; return }' automation/desktop/mac/IdeStore.swift && grep -qF 'applyOptimisticWaitingState(to: &nextTasks, approvals: &nextApprovals, requestGen: reqGen)' automation/desktop/mac/IdeStore.swift && grep -qF 'markWaitingClearedOptimistically(' automation/desktop/mac/StructuredReview.swift && grep -qF 'markWaitingClearedOptimistically(' automation/desktop/mac/IdeStoreActions.swift || { echo "FAIL: #3958 optimistic waiting/approval guard or queued refreshState missing on Mac" >&2; exit 1; }
grep -qF 'var sessionDraftKey: String' automation/desktop/mac/IdeStoreDrafts.swift && grep -qF 'saveDraft(sessionDraftKey, input)' automation/desktop/mac/IdeStore.swift && grep -qF ': s.sessionDraftKey' automation/desktop/mac/Composer.swift && grep -qF '.id("task-overlay-composer-\(item.id)")' automation/desktop/mac/TaskDetailOverlay.swift && grep -qF 'overlayPendingQuote' automation/desktop/mac/CalmRailV5.swift && grep -qF 'let isTask = key.hasPrefix("task:")' automation/desktop/mac/IdeStoreActions.swift && grep -qF 'overlayPendingQuote = nil; overlayPendingElement = nil; overlayPendingAttachments.removeAll()' automation/desktop/mac/CalmRailV5.swift || { echo "FAIL: #3855/#3959 main project vs per-task draft isolation guard failed on Mac" >&2; exit 1; }
for f in automation/desktop/mac/CalmRailV5.swift automation/desktop/mac/CalmRailLead.swift automation/desktop/mac/CalmRailRightPanel.swift automation/desktop/mac/Models.swift automation/desktop/mac/IdeStoreActions.swift automation/desktop/mac/IdeStoreParse.swift automation/desktop/mac/IdeStore.swift; do
    lines=$(wc -l < "$f" | tr -d ' ')
    [ "$lines" -le 1500 ] || { echo "FAIL: $f exceeds 1500 LOC budget ($lines)" >&2; exit 1; }
done
if [ "$(uname -s)" = "Darwin" ]; then
    swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/chat-tests"
    "$testdir/chat-tests"
else
    echo "PASS: static Mac HiveIDE guards (skipped Darwin-only swiftc harness on $(uname -s))"
fi

if grep -rn -iE 'lifePlanner|LifePlanner|CoachPage|LifeCoach|Life Coach|life-coach|coachTab|coach_turn|life_os|life_planner|stageInLifeCoach|Stage in Life Coach|coach_workspace|CoachNextHUD|/api/life/' automation/desktop/mac/*.swift; then
  echo "FAIL: Life Coach references remain in Mac desktop source" >&2
  exit 1
fi
