#!/bin/sh
# Static Mac/Web/Server regression guards and 1,500 LOC budget checks for Hive Desktop.
# @synthesis: Stage 2 Mac cutover to shared Svelte 5 UI inside HiveWebShellView; retired static guards targeting the 25 deleted SwiftUI view files while preserving all native macOS, Svelte 5, standalone HTML, Windows, and server guards.
set -eu
cd "$(dirname "$0")/../.."

# 1. All 25 duplicated SwiftUI main-window view files stay deleted
for retired in \
    CalmRailV5.swift CalmRailLead.swift CalmRailPages.swift CalmRailSessionView.swift CalmRailRightPanel.swift \
    IdeStoreRightPanel.swift PromptTimelineView.swift Composer.swift ComposerMentions.swift ComposerSendQueueButton.swift \
    TaskOutcomes.swift TaskDetailOverlay.swift StructuredReview.swift FileViewer.swift InlineDiffView.swift \
    ProjectBrowserPanel.swift ImageLightbox.swift LatexMath.swift Chat.swift Pages.swift \
    AutopilotSheet.swift QrCodeView.swift TraceCraftHelpers.swift IdeStoreDrafts.swift Workspace.swift \
    FocusViews.swift WorkspaceModes.swift ObjectLenses.swift; do
    [ ! -f "automation/desktop/mac/$retired" ] || { echo "FAIL: Retired SwiftUI file still exists: automation/desktop/mac/$retired" >&2; exit 1; }
done
[ ! -f product-design/web/focus.js ] && [ ! -f product-design/web/index.html ] || { echo "FAIL: Legacy product-design/web shell files must stay absent" >&2; exit 1; }

# 2. 1,500 LOC budget across all kept Mac Swift files and desktop test harnesses
for f in automation/desktop/mac/*.swift automation/desktop/chat.test.sh automation/desktop/web_bridge.test.sh automation/desktop/media_audio.test.sh; do
    lines=$(wc -l < "$f" | tr -d ' ')
    [ "$lines" -le 1500 ] || { echo "FAIL: $f exceeds 1500 LOC budget ($lines)" >&2; exit 1; }
done

# 3. Single-window Mac thin-WKWebView shell, MenuBar lifecycle, EventKit, and nav:open wiring
grep -q 'Window("Hive", id: "main")' automation/desktop/mac/HiveIDE*.swift \
    && ! grep -q 'WindowGroup("Hive"' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'HiveWebShellView()' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'setActivationPolicy(.accessory)' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'setActivationPolicy(.regular)' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'didExitFullScreenNotification' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'import UserNotifications' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'pendingTtsDownload' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'func runAppleEventKit(' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'func tagHiveAppleItem(' automation/desktop/mac/HiveIDE*.swift \
    && grep -q 'HiveWebBridge.shared.pushEvent("nav:open"' automation/desktop/mac/HiveIDE*.swift \
    || { echo "FAIL: HiveIDE single-window WKWebView shell, lifecycle, EventKit, or nav:open guard failed" >&2; exit 1; }

# 4. HiveWebShell + HiveWebBridge + Svelte 5 Mac shell & package.sh bundling
grep -q 'class HiveAppSchemeHandler' automation/desktop/mac/HiveWebShell.swift \
    && grep -q 'WKURLSchemeHandler' automation/desktop/mac/HiveWebShell.swift \
    && grep -q 'HiveShellWebView' automation/desktop/mac/HiveWebShell.swift \
    && grep -q 'cfg.mediaTypesRequiringUserActionForPlayback = \[\]' automation/desktop/mac/HiveWebShell.swift \
    && ! grep -q 'loadHTMLString(' automation/desktop/mac/HiveWebShell.swift \
    && grep -q 'class HiveWebBridge' automation/desktop/mac/WebBridge.swift \
    && grep -q 'host:status' automation/desktop/mac/WebBridge.swift \
    && grep -q 'voice:transcript' automation/desktop/mac/WebBridge.swift \
    && grep -q 'app:flushDrafts' automation/desktop/mac/WebBridge.swift \
    && grep -q 'Contents/Resources/web' automation/desktop/package.sh \
    && grep -q 'product-design/app/dist' automation/desktop/package.sh \
    && ! grep -q 'open -g -n ' automation/desktop/package.sh \
    && grep -q 'dataset.platform' product-design/app/src/App.svelte \
    && grep -q 'data-mac-host-banner="1"' product-design/app/src/App.svelte \
    && grep -q ":root\[data-platform='mac'\] .sidebar" product-design/app/src/styles/app.css \
    || { echo "FAIL: HiveWebShell, WebBridge, Svelte Mac shell, or package.sh bundling guard failed" >&2; exit 1; }

# 5. Global Mac Swift hygiene (no .sheet, safe JSON, no bare shortcuts, no disclosure triangles, no sparkles, no yellow, no middle dots, no Life Coach/Classic toggles)
! grep -q '\.sheet(' automation/desktop/mac/*.swift \
    && [ "$(grep -rn 'JSONSerialization\.data(withJSONObject:' automation/desktop/mac/*.swift | grep -v 'Models\.swift:' | wc -l | tr -d ' ')" = "0" ] \
    && ! grep -rnE '\.keyboardShortcut\("[^"]+",\s*modifiers:\s*\[\]\)' automation/desktop/mac/*.swift \
    && ! grep -qF 'DisclosureGroup' automation/desktop/mac/*.swift automation/phone/ios/ui/*.swift \
    && ! grep -rqE '[▸▾▶▼►◄]' automation/desktop/mac/*.swift automation/phone/ios/ui/*.swift product-design/app/src/components product-design/app/src/styles \
    && ! grep -qE '"(sparkles|wand\.and\.stars)"' automation/desktop/mac/*.swift automation/phone/ios/ui/*.swift \
    && ! grep -qE '(active|on|selected) \? \.semibold : \.(medium|regular)' automation/desktop/mac/DesignSystem.swift \
    && ! grep -qF '0xEAB354' automation/desktop/mac/DesignSystem.swift \
    && grep -q 'metaFont' automation/desktop/mac/DesignSystem.swift \
    && grep -q 'bodyFont' automation/desktop/mac/DesignSystem.swift \
    && grep -q 'subheadFont' automation/desktop/mac/DesignSystem.swift \
    && grep -q 'titleFont' automation/desktop/mac/DesignSystem.swift \
    && grep -q 'CAShapeLayer' automation/desktop/mac/DesignSystem.swift \
    && ! grep -q 'NSProgressIndicator' automation/desktop/mac/DesignSystem.swift \
    && ! grep -qF '·' automation/desktop/mac/*.swift \
    && ! grep -rqE 'Classic layout|Switch to Classic|FocusLayoutToggle|FocusHomeView|CalmRailLayoutSettingRow|hive\.ui\.calmRailV5|hive\.focusLayout|toggleCalmRailV5|layout-toggle' automation/desktop/mac/*.swift product-design/app/src \
    || { echo "FAIL: Global Mac Swift hygiene / design system guard failed" >&2; exit 1; }

if grep -rn -iE 'lifePlanner|LifePlanner|CoachPage|LifeCoach|Life Coach|life-coach|coachTab|coach_turn|life_os|life_planner|stageInLifeCoach|Stage in Life Coach|coach_workspace|CoachNextHUD|/api/life/' automation/desktop/mac/*.swift; then
    echo "FAIL: Life Coach references remain in Mac desktop source" >&2
    exit 1
fi

! grep -qE 'CodebaseAuditView|TerminalPane|AlwaysOnAgent|SpecialistItem|OwnerTaskReplyBar|OwnerTaskActionBlockView|QrPairingModal|ChatHistoryDropHost|struct ChatView:' automation/desktop/mac/*.swift \
    && ! grep -q '/api/requests' automation/desktop/mac/*.swift \
    && grep -q '/api/sessions' automation/desktop/mac/DurableOutbox.swift \
    && grep -q '/api/sessions' automation/desktop/mac/QuickBar.swift \
    || { echo "FAIL: Retired Mac symbol or /api/sessions guard failed" >&2; exit 1; }

# 6. Native Mac Capabilities: ApprovalsHUD + MediaSupport, QuickBar, VoiceEngine + VoiceChunker, RuntimeSync + TTS, IdeStore background polling
grep -qF 'static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'func normalizeMediaHTML(' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'static let mediaScript =' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'MediaSupport.sharedMediaDataStore' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'MediaSupport.normalizeMediaHTML(' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -q 'of \\(items.count) approvals' automation/desktop/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Button("Always allow")' automation/desktop/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Tag(text: "Ready for you"' automation/desktop/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'showDetails' automation/desktop/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Technical details' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF '"Expand"' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'host.layoutSubtreeIfNeeded()' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 's.requestOpenTaskOverlay(a.taskId)' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'hud.expandedReview = false' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'a.cleanPurpose' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'ApprovalHUDPanel: QuickBarPanel, VoiceOverlayExemptPanel' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'UpdateIndicatorPanel: NSPanel, VoiceOverlayExemptPanel' automation/desktop/mac/ApprovalsHUD*.swift \
    && grep -qF 'MacControlPanel: NSPanel, VoiceOverlayExemptPanel' automation/desktop/mac/ApprovalsHUD*.swift \
    || { echo "FAIL: ApprovalsHUD / MediaSupport / VoiceOverlayExemptPanel guard failed" >&2; exit 1; }

grep -qF 'isImmediateEscapeCancelActive' automation/desktop/mac/QuickBar*.swift \
    && grep -qF 'MediaSupport.sharedMediaDataStore' automation/desktop/mac/QuickBar*.swift \
    && grep -qF 'MediaSupport.prepareMediaDoc(' automation/desktop/mac/QuickBar*.swift \
    && ! grep -qF 'loadHTMLString(' automation/desktop/mac/QuickBar*.swift \
    && grep -qF 'tv.allowsUndo = true' automation/desktop/mac/QuickBar*.swift \
    && grep -qF 'func handleUndoRedoKey(' automation/desktop/mac/QuickBar*.swift \
    || { echo "FAIL: QuickBar native capabilities guard failed" >&2; exit 1; }

grep -q 'installTap(onBus: 0, bufferSize: 1024, format: nil)' automation/desktop/mac/VoiceEngine*.swift \
    && ! grep -q 'Pasted · Copied' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'sessionGeneration' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'overallTranscriptionBudget' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'if warmRes != nil { return ("", false) }' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'noiseFloorRms' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'applyTranscriptionResultIfCurrent' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'recoverPendingRecordingIfAny' automation/desktop/mac/VoiceEngine*.swift \
    && grep -qF 'enum VoiceChunker' automation/desktop/mac/VoiceChunker*.swift \
    || { echo "FAIL: VoiceEngine / VoiceChunker native capabilities guard failed" >&2; exit 1; }

grep -q 'class MacTtsPlaybackDelegate' automation/desktop/mac/RuntimeSync*.swift \
    && grep -q 'class WarmKokoroWorker' automation/desktop/mac/RuntimeSync*.swift \
    && grep -q 'flushAllDraftsSynchronously' automation/desktop/mac/RuntimeSync*.swift \
    && grep -q 'resolve-event' automation/desktop/mac/RuntimeSync*.swift \
    && grep -qF 'static func settingsUpdateSubtitle(' automation/desktop/mac/RuntimeSync*.swift \
    && ! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' automation/desktop/mac/RuntimeSyncUpdater.swift | grep -qE 'quitCompletely|NSApp\.terminate') \
    || { echo "FAIL: RuntimeSync TTS / updater / flushDrafts guard failed" >&2; exit 1; }

grep -q 'parseDashboardState' automation/desktop/mac/IdeStore.swift \
    && grep -q 'dockTile.badgeLabel' automation/desktop/mac/IdeStore.swift \
    && grep -q 'UNUserNotificationCenter' automation/desktop/mac/IdeStore.swift \
    && grep -qF 'openTaskOverlaySeq' automation/desktop/mac/IdeStore.swift \
    && grep -qF 'func requestOpenTaskOverlay(' automation/desktop/mac/IdeStore.swift \
    && grep -qF 'var contextProjectLabel: String' automation/desktop/mac/Models.swift \
    && grep -qF 'var online: Bool? = nil' automation/desktop/mac/Models.swift \
    && grep -qF 'subagent_owner_waiting_count' automation/desktop/mac/IdeStoreParse.swift \
    && grep -qF 'waiting_subagent_ids' automation/desktop/mac/IdeStoreParse.swift \
    && grep -qF 'session_is_external' automation/desktop/mac/IdeStoreParse.swift \
    && grep -qF 'execution_target' automation/desktop/mac/IdeStoreParse.swift \
    && ! grep -qF 'title.isEmpty ? "Task #\(tid)"' automation/desktop/mac/IdeStore.swift \
    || { echo "FAIL: IdeStore / Models / IdeStoreParse background state guard failed" >&2; exit 1; }

# 7. Shared Svelte 5 UI, Windows, Standalone HTML, and Server regression guards
[ ! -f automation/desktop/windows/HiveIDE.Pages.cs ] \
    && grep -q 'Microsoft.Web.WebView2' automation/desktop/windows/HiveIDE.csproj \
    && grep -q 'class HiveWebShell' automation/desktop/windows/HiveWebShell.cs \
    && grep -q 'class WebBridge' automation/desktop/windows/WebBridge.cs \
    && grep -q 'window.__hiveNativePlatform' automation/desktop/windows/WebBridge.cs \
    && grep -q 'stage/web' automation/desktop/package.sh \
    && grep -qF 'should_trade_key' system/server/api/mod.rs \
    && grep -qF 'preload="metadata"' product-design/app/src/components/right-panel/FullFileDiffViewer.svelte \
    && grep -qF 'allow="autoplay; fullscreen" allowfullscreen' product-design/app/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'upgradeOutcomeMedia' product-design/web/mcp-tasks.html \
    && grep -qF 'primeMedia' product-design/web/hive-kit.html \
    && grep -qF 'hive:clearSelection' product-design/web/hive-kit.html \
    && grep -qF 'hive:clearSelection' product-design/app/src/components/inspector/TaskDetailView.svelte \
    && grep -qF '::-webkit-details-marker' product-design/app/src/styles/tokens.css \
    && grep -qF '::-webkit-details-marker' product-design/web/hive-kit.html \
    && ! grep -rqE '[▸▶]' product-design/app/src/components product-design/app/src/styles product-design/web/knowledge.html product-design/web/mcp-tasks.html \
    && grep -qF 'data-handoff-header="1"' product-design/app/src/components/views/PromptTimeline.svelte \
    && grep -qF 'data-prompt-timeline="1"' product-design/app/src/components/views/PromptTimeline.svelte \
    && grep -qF 'data-lb-prev="1"' product-design/app/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-next="1"' product-design/app/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-count="1"' product-design/app/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-quote="1"' product-design/app/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'client_msg_id' product-design/app/src/lib/stores/hive.svelte.ts \
    && grep -qF 'flushOutbox' product-design/app/src/lib/stores/hive.svelte.ts \
    && grep -qF 'loadOutcome(tid, true)' product-design/app/src/lib/stores/hive.svelte.ts \
    && grep -qF 'loadTimeline(' product-design/app/src/lib/stores/hive.svelte.ts \
    && grep -qF "PFX = 'hive.rp.v2.'" product-design/app/src/lib/stores/rightPanel.svelte.ts \
    && grep -qF 'supportsRightSidebar' product-design/app/src/lib/stores/rightPanel.svelte.ts \
    && grep -qF 'formatDurationCompact' product-design/app/src/lib/utils/format.ts \
    && grep -qF 'computeWallClockMs(' product-design/app/src/lib/utils/format.ts \
    && grep -qF 'isBookkeepingStep' product-design/app/src/lib/utils/steps.ts \
    && grep -qF 'cleanLabel(' product-design/app/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'outcome?.follow_up ?? task.follow_up' product-design/app/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'mergeFileWithInlineDiff' product-design/app/src/components/right-panel/FullFileDiffViewer.svelte \
    && grep -qF '.dock-wrap{' product-design/app/src/styles/app.css \
    && grep -qF '.dock-box:focus-within' product-design/app/src/components/composer/BottomDockComposer.svelte \
    && grep -qF '.kbd-hint' product-design/app/src/styles/tokens.css \
    && grep -qF '.kbd-hint, .cmdk-trigger, kbd { display: none !important; }' product-design/app/src/styles/mobile.css \
    && ! grep -qE '\.(step-out|tl-think-body)\b[^{]*\{[^}]*border(-left)?\s*:\s*[1-9]' product-design/app/src/styles/app.css product-design/app/src/components/views/PromptTimeline.svelte \
    && ! grep -rq --exclude='*.test.ts' 'Your tasks' product-design/app/src/components \
    && ! grep -rq --exclude='*.test.ts' 'Owner tasks' product-design/app/src/components \
    && ! grep -rqF 'Open Workspace view' product-design/app/src/components \
    && ! grep -rqF 'Review unread' product-design/app/src/components \
    && ! grep -rqF '/api/chat?id=0' product-design/app/src \
    && ! grep -rqF 'Waiting on #' product-design/app/src/components \
    && ! grep -rqF 'data-outcome-select-toggle' product-design/app/src \
    && ! grep -rqF 'v5-tl-replies' product-design/app/src \
    && ! grep -rqF 'v5-tl-who' product-design/app/src \
    && ! grep -rqF 'v5-row-hover-acts' product-design/app/src \
    && ! grep -rqE 'v5-sub-reply-form|v5-sub-reply-inp|v5-lead-start-composer|v5-lead-start-inp' product-design/app/src \
    && ! grep -rqE 'Machine Code|Open MachineBrowser|machine-render|InteractiveDeliverablesBar|v5-deliv-bar' product-design/app/src/components \
    && ! grep -rqF '/ ~' product-design/app/src/components \
    || { echo "FAIL: Shared Svelte 5, Windows, or standalone HTML guard failed" >&2; exit 1; }

grep -qF 'pub fn backfill_historical_prompt_provenance' system/server/db/mod.rs \
    && grep -qF 'fn schema_indexes_never_reference_post_alter_columns' system/server/db/mod.rs \
    && grep -qF 'fn legacy_db_missing_requests_project_and_thread_root_migrates_cleanly' system/server/db/mod.rs \
    && grep -qF 'requests_project_at' system/server/db/mod.rs system/server/db/schema.rs \
    && ! awk '/pub const SCHEMA/,/^";$/' system/server/db/schema.rs | grep -qE 'requests_project_at|tasks_agent_thread' \
    && grep -qF 'log_agent_who_id' system/server/db/mod.rs system/server/db/schema.rs \
    && grep -qF 'build_slice_traces(hive, sc, &ps, slice, false)' system/server/api/timeline.rs system/server/api/timeline/*.rs \
    && ! grep -qF "from requests where status!='dropped' order by at desc, id desc limit 1200" system/server/api/timeline.rs system/server/api/timeline/*.rs \
    && grep -qF "kind in ('owner_steer','queued_owner')" system/server/api/timeline.rs system/server/api/timeline/*.rs \
    && grep -qF 'is_ck_or_backed' system/server/hive/scheduler_lifecycle.rs system/server/hive/scheduler_lifecycle/*.rs \
    || { echo "FAIL: Server DB/timeline/scheduler guard failed" >&2; exit 1; }

echo "PASS: chat_static.test.sh (Mac thin-WKWebView cutover + native macOS + Svelte 5 + Server guards)"
