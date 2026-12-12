#!/bin/sh
# Exercise the native editor and chat attribution on macOS without driving the owner's UI.
set -eu
cd "$(dirname "$0")/../.."
testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT
sed '/^@main$/d' automation/desktop/mac/HiveIDE.swift > "$testdir/ChatTests.swift"
cat >> "$testdir/ChatTests.swift" <<'SWIFT'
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
        editor.submit = { sent += 1 }
        editor.string = "first line"
        editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
        func enter(_ modifiers: NSEvent.ModifierFlags) -> NSEvent {
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: 0, windowNumber: 0, context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36)!
        }
        editor.keyDown(with: enter(.shift))
        precondition(editor.string == "first line\n", "Shift+Enter must insert a newline")
        precondition(sent == 0, "Shift+Enter must not send")
        editor.keyDown(with: enter([]))
        precondition(sent == 1, "Enter must send once")
        precondition(editor.string.isEmpty, "Enter must clear the native editor immediately")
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
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "") == "1.889", "Newer on-disk app version must trigger built-in update prompt")
        precondition(AppUpdateIndicator.pendingVersion(running: "1.889", disk: "1.889", dismissed: "") == nil, "Matching app version must not trigger update prompt")
        precondition(AppUpdateIndicator.pendingVersion(running: "1.877", disk: "1.889", dismissed: "1.889") == nil, "Dismissed version must stay hidden until a newer version lands")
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
        // ScreenPointerMath geometry, anchor flip/clamp, password role redaction, and strict session instruction isolation.
        let cgRect = CGRect(x: 200, y: 120, width: 320, height: 80)
        let nsRect = ScreenPointerMath.cgToAppKit(cgRect, primaryHeight: 900)
        precondition(nsRect == CGRect(x: 200, y: 700, width: 320, height: 80), "CG to AppKit rect conversion must invert Y cleanly")
        precondition(ScreenPointerMath.appKitToCG(CGPoint(x: 200, y: 700), primaryHeight: 900) == CGPoint(x: 200, y: 200), "AppKit to CG point conversion must invert Y cleanly")
        precondition(ScreenPointerMath.dragSelectionRect(start: CGPoint(x: 300, y: 240), end: CGPoint(x: 100, y: 80)) == CGRect(x: 100, y: 80, width: 200, height: 160), "Reverse drag must normalize to positive rect")
        let vis = CGRect(x: 0, y: 0, width: 1440, height: 900)
        let below = ScreenPointerMath.anchorCardFrame(target: CGRect(x: 400, y: 500, width: 240, height: 80), cardSize: CGSize(width: 420, height: 52), visibleFrame: vis)
        precondition(below.maxY <= 500 && below.minX >= 12 && below.maxX <= 1428, "Card must anchor below target when space exists")
        let flipped = ScreenPointerMath.anchorCardFrame(target: CGRect(x: 10, y: 10, width: 200, height: 40), cardSize: CGSize(width: 420, height: 80), visibleFrame: vis)
        precondition(flipped.minY >= 50 && flipped.minX >= 12, "Card must flip above target near bottom edge and clamp horizontally")
        precondition(ScreenPointerMath.isSensitiveRole(role: "AXSecureTextField", subrole: "") && !ScreenPointerMath.isSensitiveRole(role: "AXTextField", subrole: ""), "Password fields must be flagged sensitive")
        precondition(ScreenPointerMath.truncateContext(String(repeating: "a", count: 4000), maxChars: 100).count <= 100, "Context truncation must respect maxChars")
        let sessTasks = [TaskItem(id: 10, title: "Hive work", status: "working", project: "", need: "", updated: 100, agentRole: "external", agentName: "antigravity:conv-hive", requestId: 55)]
        let insOwn = InstructionItem(id: 1, text: "Build pointer", project: "hive", harness: "antigravity", status: "open", session: "conv-hive")
        let insOther = InstructionItem(id: 2, text: "OmniCodec training", project: "omni_codec", harness: "antigravity", status: "open", session: "conv-omni")
        let insGlobal = InstructionItem(id: 3, text: "Unscoped", project: "", harness: "web", status: "open", session: "")
        precondition(IdeStore.sessionMatches(insOwn, for: sessTasks), "Own session instruction must match")
        precondition(!IdeStore.sessionMatches(insOther, for: sessTasks), "Other conversation instruction must never leak across sessions")
        precondition(!IdeStore.sessionMatches(insGlobal, for: sessTasks), "Empty-session instruction must never leak into unrelated empty-project task")
        print("PASS: native Shift+Enter, Enter, worker inputs, attribution, new-worker link, rules layout, single-instance guard, built-in update prompt, take-back control, live dialogue, screen pointer, session isolation")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir/ChatTests.swift" -o "$testdir/chat-tests"
"$testdir/chat-tests"
