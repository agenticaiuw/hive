#!/bin/sh
# Exercise the native editor and chat attribution on macOS without driving the owner's UI.
set -eu
cd "$(dirname "$0")/../.."
testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT
for f in automation/desktop/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/ChatTests.swift" <<'SWIFT'
import AppKit
import Foundation

@main
struct ChatTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        let suite = "hive-chat-selection-tests-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let first = IdeStore(defaults: defaults, startPolling: false)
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
        precondition(entries.count == 4, "Worker inputs must remain visible")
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
        let sampleRules = [
            RuleItem(id: 1, text: "Always test", scope: "", code: ""),
            RuleItem(id: 2, text: "Use Safari", scope: "app:Safari", code: ""),
            RuleItem(id: 3, text: "Push main", scope: "folder:/tmp/hive", code: ""),
            RuleItem(id: 4, text: "Keep lean", scope: "folder:/tmp/hive", code: ""),
        ]
        let summary = RulesPage.scopeSummary(sampleRules)
        precondition(summary.map(\.scope) == ["", "folder:/tmp/hive", "app:Safari"], "Global rules first, then scopes by count descending")
        let scoped = RulesPage.organize(sampleRules, scope: "folder:/tmp/hive", query: "")
        precondition(scoped.count == 1 && scoped[0].rules.count == 2, "Scope filter must isolate selected scope")
        let searched = RulesPage.organize(sampleRules, scope: nil, query: "r2")
        precondition(searched.count == 1 && searched[0].rules.map(\.id) == [2], "Rule search must match by rule ID")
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
        precondition(AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: false), "Idle Hive must auto-relaunch silently in background")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: true, hasKeyWindow: false, voiceBusy: false), "Active Hive app must not interrupt the owner")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: true, voiceBusy: false), "Focused Hive window must not auto-relaunch mid-interaction")
        precondition(!AppUpdateIndicator.shouldAutoRelaunch(appActive: false, hasKeyWindow: false, voiceBusy: true), "Active voice dictation must not be interrupted by update relaunch")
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
        precondition(IdeStore.isVmConnected(nodeServer: "iroh://abc123", statusServer: "http://127.0.0.1:8791", serverOnline: true, nodes: [], now: 1000), "Connected P2P Oracle VM must report vmConnected=true even when status.json writes 127.0.0.1:8791")
        precondition(!IdeStore.isVmConnected(nodeServer: "http://127.0.0.1:8790", statusServer: "http://127.0.0.1:8790", serverOnline: true, nodes: [], now: 1000), "Local Mac server must report vmConnected=false")
        precondition(!IdeStore.isVmConnected(nodeServer: "iroh://abc123", statusServer: "http://127.0.0.1:8791", serverOnline: false, nodes: [], now: 1000), "Offline VM must fall back to vmConnected=false")
        let calObj = ObjectItem(["id": 1, "kind": "calendar_sync", "title": "Cal", "summary": "2 upcoming events · 1 open reminder", "data": ["events": [["title": "A"]]]])
        precondition(calObj.summary == "2 upcoming events · 1 open reminder" && !calObj.summary.contains("("), "Data card summary must use clean server summary with zero NSArray dumps")
        let trObj = ObjectItem(["id": 2, "kind": "transcript", "title": "Hello", "data": ["text": "Hello world"]])
        precondition(trObj.summary.isEmpty && trObj.text == "Hello world", "Transcript cards must not duplicate text in summary")
        let parentT = TaskItem(id: 50, title: "Parent", status: "working", project: "p", need: "", updated: 200)
        let childT = TaskItem(id: 51, title: "Child", status: "idle", project: "p", need: "", updated: 199, parentTaskId: 50)
        precondition(BoardSession.grouped([parentT, childT]).map(\.focus.id) == [50], "Child tasks must not inflate Agents board when parent exists")
        let subEntries = IdeStore.entries([["id": 9, "who": "subagent", "text": "{\"name\":\"CSS reviewer\",\"status\":\"working\",\"summary\":\"Checking styles\"}"]], inTask: true)
        precondition(subEntries.count == 1 && subEntries[0].text == "Subagent · CSS reviewer · working" && subEntries[0].detail.contains("Checking styles"), "Subagent activity rows must format cleanly")
        let fileEntries = IdeStore.entries([["id": 10, "who": "files", "text": "{\"changes\":[{\"kind\":\"update\",\"path\":\"/var/lib/hive/work/pnp/lean/PnpLean/PortTour.lean\"}],\"id\":\"item_112\",\"status\":\"completed\",\"type\":\"file_change\"}"]], inTask: true)
        precondition(fileEntries.count == 1 && fileEntries[0].who == "tool" && fileEntries[0].text == "Updated PnpLean/PortTour.lean" && !fileEntries[0].text.contains("{"), "Codex file_change JSON must format cleanly as a step")
        let subMeta = SubagentItem(["id": "u-1", "kind": "inner", "name": "Hubble", "status": "done", "model": "gpt-6.3-astra", "effort": "max", "has_history": true])
        precondition(subMeta.model == "gpt-6.3-astra" && subMeta.effort == "max" && subMeta.hasHistory, "SubagentItem must preserve model, effort, and hasHistory")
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
        let sigFull = MacControlIndicator.parseSignal("1900000000.5|full|Focus Fortress — Install pkg"), sigApp = MacControlIndicator.parseSignal("1900000000.5|app|System Settings")
        precondition(sigFull.deadline == 1900000000.5 && !sigFull.quiet && sigFull.label == "Focus Fortress — Install pkg", "Control signal must preserve exact takeover task label")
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
        first.markReviewed(doneTask)
        precondition(first.isDoneReviewed(doneTask), "Explicitly clicking Mark reviewed must move finished session into Finished")
        let syncedDone = TaskItem(id: 903, title: "Reviewed on web", status: "done", project: "", need: "", updated: 5000, reviewedAt: 5000)
        precondition(first.isDoneReviewed(syncedDone), "Server-synced reviewedAt >= updated must mark done task reviewed across devices")
        let bgSync = TaskItem(id: 902, title: "Index My Life (Incremental Sync)", status: "done", project: "", need: "", updated: 5000)
        precondition(bgSync.isBackgroundService && !doneTask.isBackgroundService, "Incremental Index My Life sync runs must be flagged as background services so they stay out of Ready to Review")
        first.selectedChat = 1077
        first.loadedTask = TaskItem(id: 1077, title: "Older archived session", status: "done", project: "", need: "", updated: 4000)
        precondition(first.task?.id == 1077 && first.task?.title == "Older archived session", "Opening an older session outside /api/state must resolve via loadedTask instead of falling back to Agents home")
        let deskBeh = AppDelegate.desktopCollectionBehavior(from: [.canJoinAllSpaces, .fullScreenAuxiliary, .moveToActiveSpace])
        precondition(deskBeh.contains(.managed) && deskBeh.contains(.fullScreenPrimary) && !deskBeh.contains(.fullScreenAuxiliary) && !deskBeh.contains(.canJoinAllSpaces) && !deskBeh.contains(.moveToActiveSpace), "Main Hive window must stay on normal Desktop Spaces, never floating over fullscreen apps")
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
        precondition(VoiceEngine.escapeOutcome(listeningSeconds: nil, transcribing: true, armed: true) == .ignore, "Esc must NEVER abort active transcription")
        precondition(QuickBar.resolveFnShift(visible: false, quickBarListening: false, anyListening: false) == .openAndListen, "1st Fn+Shift opens QuickBar and listens")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: true, anyListening: true) == .finishAndSubmit, "2nd Fn+Shift while QuickBar listens finishes and auto-submits")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: true) == .stopDictation, "Fn+Shift while other dictation records must stop dictation, never hide QuickBar")
        precondition(QuickBar.resolveFnShift(visible: true, quickBarListening: false, anyListening: false) == .hide, "Fn+Shift when QuickBar is idle hides it")
        let qbBody = QuickBar.sessionPayload(prompt: "What should I eat?", frontApp: "Safari", provider: "codex", model: "", effort: "high", mode: "build")
        precondition(QuickBar.sessionEndpoint == "/api/sessions" && qbBody["prompt"] as? String == "What should I eat?" && qbBody["node"] as? String == "quickbar", "QuickBar must start a visible direct session via /api/sessions")
        print("PASS: native Shift+Enter, Enter, worker inputs, attribution, new-worker link, rules layout, single-instance guard, built-in update prompt, take-back control, live dialogue, background relaunch, session isolation, vmConnected P2P routing, clean summaries, child dedup, subagents, file_change formatting, operational KB & rule telemetry, voice-first QuickBar & Esc cancel")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/chat-tests"
grep -q 'Window("Hive", id: "main")' automation/desktop/mac/HiveIDE.swift && ! grep -q 'WindowGroup("Hive"' automation/desktop/mac/HiveIDE.swift && ! grep -q 'setActivationPolicy(.accessory)' automation/desktop/mac/HiveIDE.swift || { echo "FAIL: HiveIDEApp must stay a .regular single-window app so macOS never opens Hive over fullscreen Spaces" >&2; exit 1; }
grep -q 'Index My Life' automation/desktop/mac/Pages.swift && grep -q 'Start indexing' automation/desktop/mac/Pages.swift && ! grep -q 'Deep (~3–6 hr)' automation/desktop/mac/Pages.swift && ! grep -q '10,000×' automation/desktop/mac/Pages.swift && ! grep -q 'CoALA/Letta' automation/desktop/mac/Pages.swift || { echo "FAIL: Index My Life must use a single clean start action without depth tiers or boilerplate KB subtitles" >&2; exit 1; }
! grep -q '\.sheet(' automation/desktop/mac/*.swift || { echo "FAIL: All Hive Desktop modals must use click-outside dismissible overlays (ModalBackdrop), never .sheet()" >&2; exit 1; }
"$testdir/chat-tests"
