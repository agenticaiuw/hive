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
    [ ! -f "apps/mac/$retired" ] || { echo "FAIL: Retired SwiftUI file still exists: apps/mac/$retired" >&2; exit 1; }
done
[ ! -f apps/ui/web/focus.js ] && [ ! -f apps/ui/web/index.html ] || { echo "FAIL: Legacy product-design/web shell files must stay absent" >&2; exit 1; }

# 2. 1,500 LOC budget across all kept Mac Swift files and desktop test harnesses
for f in apps/mac/*.swift apps/mac/chat.test.sh apps/mac/web_bridge.test.sh apps/mac/media_audio.test.sh; do
    lines=$(wc -l < "$f" | tr -d ' ')
    [ "$lines" -le 1500 ] || { echo "FAIL: $f exceeds 1500 LOC budget ($lines)" >&2; exit 1; }
done

# 3. Single-window Mac thin-WKWebView shell, MenuBar lifecycle, EventKit, and nav:open wiring
grep -q 'Window("Hive", id: "main")' apps/mac/HiveIDE*.swift \
    && ! grep -q 'WindowGroup("Hive"' apps/mac/HiveIDE*.swift \
    && grep -q 'HiveWebShellView()' apps/mac/HiveIDE*.swift \
    && grep -q 'setActivationPolicy(.accessory)' apps/mac/HiveIDE*.swift \
    && grep -q 'setActivationPolicy(.regular)' apps/mac/HiveIDE*.swift \
    && grep -q 'didExitFullScreenNotification' apps/mac/HiveIDE*.swift \
    && grep -q 'import UserNotifications' apps/mac/HiveIDE*.swift \
    && grep -q 'pendingTtsDownload' apps/mac/HiveIDE*.swift \
    && grep -q 'func runAppleEventKit(' apps/mac/HiveIDE*.swift \
    && grep -q 'func tagHiveAppleItem(' apps/mac/HiveIDE*.swift \
    && grep -q 'HiveWebBridge.shared.pushEvent("nav:open"' apps/mac/HiveIDE*.swift \
    || { echo "FAIL: HiveIDE single-window WKWebView shell, lifecycle, EventKit, or nav:open guard failed" >&2; exit 1; }

# 4. HiveWebShell + HiveWebBridge + Svelte 5 Mac shell & package.sh bundling
grep -q 'class HiveAppSchemeHandler' apps/mac/HiveWebShell.swift \
    && grep -q 'WKURLSchemeHandler' apps/mac/HiveWebShell.swift \
    && grep -q 'HiveShellWebView' apps/mac/HiveWebShell.swift \
    && grep -q 'cfg.mediaTypesRequiringUserActionForPlayback = \[\]' apps/mac/HiveWebShell.swift \
    && ! grep -q 'loadHTMLString(' apps/mac/HiveWebShell.swift \
    && grep -q 'class HiveWebBridge' apps/mac/WebBridge.swift \
    && grep -q 'host:status' apps/mac/WebBridge.swift \
    && grep -q 'voice:transcript' apps/mac/WebBridge.swift \
    && grep -q 'app:flushDrafts' apps/mac/WebBridge.swift \
    && grep -q 'Contents/Resources/web' apps/mac/package.sh \
    && grep -q 'apps/ui/dist' apps/mac/package.sh \
    && ! grep -q 'open -g -n ' apps/mac/package.sh \
    && grep -q 'dataset.platform' apps/ui/src/App.svelte \
    && grep -q 'data-mac-host-banner="1"' apps/ui/src/App.svelte \
    && grep -q ":root\[data-platform='mac'\] .sidebar" apps/ui/src/styles/app.css \
    || { echo "FAIL: HiveWebShell, WebBridge, Svelte Mac shell, or package.sh bundling guard failed" >&2; exit 1; }

# 5. Global Mac Swift hygiene (no .sheet, safe JSON, no bare shortcuts, no disclosure triangles, no sparkles, no yellow, no middle dots, no Life Coach/Classic toggles)
! grep -q '\.sheet(' apps/mac/*.swift \
    && [ "$(grep -rn 'JSONSerialization\.data(withJSONObject:' apps/mac/*.swift | grep -v 'Models\.swift:' | wc -l | tr -d ' ')" = "0" ] \
    && ! grep -rnE '\.keyboardShortcut\("[^"]+",\s*modifiers:\s*\[\]\)' apps/mac/*.swift \
    && ! grep -qF 'DisclosureGroup' apps/mac/*.swift apps/ios/ui/*.swift \
    && ! grep -rqE '[▸▾▶▼►◄]' apps/mac/*.swift apps/ios/ui/*.swift apps/ui/src/components apps/ui/src/styles \
    && ! grep -qE '"(sparkles|wand\.and\.stars)"' apps/mac/*.swift apps/ios/ui/*.swift \
    && ! grep -qE '(active|on|selected) \? \.semibold : \.(medium|regular)' apps/mac/DesignSystem.swift \
    && ! grep -qF '0xEAB354' apps/mac/DesignSystem.swift \
    && grep -q 'metaFont' apps/mac/DesignSystem.swift \
    && grep -q 'bodyFont' apps/mac/DesignSystem.swift \
    && grep -q 'subheadFont' apps/mac/DesignSystem.swift \
    && grep -q 'titleFont' apps/mac/DesignSystem.swift \
    && grep -q 'CAShapeLayer' apps/mac/DesignSystem.swift \
    && ! grep -q 'NSProgressIndicator' apps/mac/DesignSystem.swift \
    && ! grep -qF '·' apps/mac/*.swift \
    && ! grep -rqE 'Classic layout|Switch to Classic|FocusLayoutToggle|FocusHomeView|CalmRailLayoutSettingRow|hive\.ui\.calmRailV5|hive\.focusLayout|toggleCalmRailV5|layout-toggle' apps/mac/*.swift apps/ui/src \
    || { echo "FAIL: Global Mac Swift hygiene / design system guard failed" >&2; exit 1; }

if grep -rn -iE 'lifePlanner|LifePlanner|CoachPage|LifeCoach|Life Coach|life-coach|coachTab|coach_turn|life_os|life_planner|stageInLifeCoach|Stage in Life Coach|coach_workspace|CoachNextHUD|/api/life/' apps/mac/*.swift; then
    echo "FAIL: Life Coach references remain in Mac desktop source" >&2
    exit 1
fi

! grep -qE 'CodebaseAuditView|TerminalPane|AlwaysOnAgent|SpecialistItem|OwnerTaskReplyBar|OwnerTaskActionBlockView|QrPairingModal|ChatHistoryDropHost|struct ChatView:' apps/mac/*.swift \
    && ! grep -q '/api/requests' apps/mac/*.swift \
    && grep -q '/api/sessions' apps/mac/DurableOutbox.swift \
    && grep -q '/api/sessions' apps/mac/QuickBar.swift \
    || { echo "FAIL: Retired Mac symbol or /api/sessions guard failed" >&2; exit 1; }

# 6. Native Mac Capabilities: ApprovalsHUD + MediaSupport, QuickBar, VoiceEngine + VoiceChunker, RuntimeSync + TTS, IdeStore background polling
grep -qF 'static let sharedMediaDataStore: WKWebsiteDataStore = .nonPersistent()' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'func normalizeMediaHTML(' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'static let mediaScript =' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'MediaSupport.sharedMediaDataStore' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'cfg.mediaTypesRequiringUserActionForPlayback = []' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'MediaSupport.normalizeMediaHTML(' apps/mac/ApprovalsHUD*.swift \
    && grep -q 'of \\(items.count) approvals' apps/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Button("Always allow")' apps/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Tag(text: "Ready for you"' apps/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'showDetails' apps/mac/ApprovalsHUD*.swift \
    && ! grep -qF 'Technical details' apps/mac/ApprovalsHUD*.swift \
    && grep -qF '"Expand"' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'host.layoutSubtreeIfNeeded()' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 's.requestOpenTaskOverlay(a.taskId)' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'hud.expandedReview = false' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'a.cleanPurpose' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'ApprovalHUDPanel: QuickBarPanel, VoiceOverlayExemptPanel' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'UpdateIndicatorPanel: NSPanel, VoiceOverlayExemptPanel' apps/mac/ApprovalsHUD*.swift \
    && grep -qF 'MacControlPanel: NSPanel, VoiceOverlayExemptPanel' apps/mac/ApprovalsHUD*.swift \
    || { echo "FAIL: ApprovalsHUD / MediaSupport / VoiceOverlayExemptPanel guard failed" >&2; exit 1; }

grep -qF 'isImmediateEscapeCancelActive' apps/mac/QuickBar*.swift \
    && grep -qF 'MediaSupport.sharedMediaDataStore' apps/mac/QuickBar*.swift \
    && grep -qF 'MediaSupport.prepareMediaDoc(' apps/mac/QuickBar*.swift \
    && ! grep -qF 'loadHTMLString(' apps/mac/QuickBar*.swift \
    && grep -qF 'tv.allowsUndo = true' apps/mac/QuickBar*.swift \
    && grep -qF 'func handleUndoRedoKey(' apps/mac/QuickBar*.swift \
    || { echo "FAIL: QuickBar native capabilities guard failed" >&2; exit 1; }

grep -q 'installTap(onBus: 0, bufferSize: 1024, format: nil)' apps/mac/VoiceEngine*.swift \
    && ! grep -q 'Pasted · Copied' apps/mac/VoiceEngine*.swift \
    && grep -qF 'sessionGeneration' apps/mac/VoiceEngine*.swift \
    && grep -qF 'overallTranscriptionBudget' apps/mac/VoiceEngine*.swift \
    && grep -qF 'if warmRes != nil { return ("", false) }' apps/mac/VoiceEngine*.swift \
    && grep -qF 'noiseFloorRms' apps/mac/VoiceEngine*.swift \
    && grep -qF 'applyTranscriptionResultIfCurrent' apps/mac/VoiceEngine*.swift \
    && grep -qF 'recoverPendingRecordingIfAny' apps/mac/VoiceEngine*.swift \
    && grep -qF 'enum VoiceChunker' apps/mac/VoiceChunker*.swift \
    || { echo "FAIL: VoiceEngine / VoiceChunker native capabilities guard failed" >&2; exit 1; }

grep -q 'class MacTtsPlaybackDelegate' apps/mac/RuntimeSync*.swift \
    && grep -q 'class WarmKokoroWorker' apps/mac/RuntimeSync*.swift \
    && grep -q 'flushAllDraftsSynchronously' apps/mac/RuntimeSync*.swift \
    && grep -q 'resolve-event' apps/mac/RuntimeSync*.swift \
    && grep -qF 'static func settingsUpdateSubtitle(' apps/mac/RuntimeSync*.swift \
    && ! (awk '/func installMacApp\(\)/,/func restartToApplyMacUpdate\(\)/' apps/mac/RuntimeSyncUpdater.swift | grep -qE 'quitCompletely|NSApp\.terminate') \
    || { echo "FAIL: RuntimeSync TTS / updater / flushDrafts guard failed" >&2; exit 1; }

grep -q 'parseDashboardState' apps/mac/IdeStore.swift \
    && grep -q 'dockTile.badgeLabel' apps/mac/IdeStore.swift \
    && grep -q 'UNUserNotificationCenter' apps/mac/IdeStore.swift \
    && grep -qF 'openTaskOverlaySeq' apps/mac/IdeStore.swift \
    && grep -qF 'func requestOpenTaskOverlay(' apps/mac/IdeStore.swift \
    && grep -qF 'var contextProjectLabel: String' apps/mac/Models.swift \
    && grep -qF 'var online: Bool? = nil' apps/mac/Models.swift \
    && grep -qF 'subagent_owner_waiting_count' apps/mac/IdeStoreParse.swift \
    && grep -qF 'waiting_subagent_ids' apps/mac/IdeStoreParse.swift \
    && grep -qF 'session_is_external' apps/mac/IdeStoreParse.swift \
    && grep -qF 'execution_target' apps/mac/IdeStoreParse.swift \
    && ! grep -qF 'title.isEmpty ? "Task #\(tid)"' apps/mac/IdeStore.swift \
    || { echo "FAIL: IdeStore / Models / IdeStoreParse background state guard failed" >&2; exit 1; }

# 7. Shared Svelte 5 UI, Windows, Standalone HTML, and Server regression guards
[ ! -f apps/windows/HiveIDE.Pages.cs ] \
    && grep -q 'Microsoft.Web.WebView2' apps/windows/HiveIDE.csproj \
    && grep -q 'class HiveWebShell' apps/windows/HiveWebShell.cs \
    && grep -q 'class WebBridge' apps/windows/WebBridge.cs \
    && grep -q 'window.__hiveNativePlatform' apps/windows/WebBridge.cs \
    && grep -q 'stage/web' apps/mac/package.sh \
    && grep -qF 'should_trade_key' system/server/api/mod.rs \
    && grep -qF 'preload="metadata"' apps/ui/src/components/right-panel/FullFileDiffViewer.svelte \
    && grep -qF 'allow="autoplay; fullscreen" allowfullscreen' apps/ui/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'upgradeOutcomeMedia' apps/ui/web/mcp-tasks.html \
    && grep -qF 'primeMedia' apps/ui/web/hive-kit.html \
    && grep -qF 'hive:clearSelection' apps/ui/web/hive-kit.html \
    && grep -qF 'hive:clearSelection' apps/ui/src/components/inspector/TaskDetailView.svelte \
    && grep -qF '::-webkit-details-marker' apps/ui/src/styles/tokens.css \
    && grep -qF '::-webkit-details-marker' apps/ui/web/hive-kit.html \
    && ! grep -rqE '[▸▶]' apps/ui/src/components apps/ui/src/styles apps/ui/web/knowledge.html apps/ui/web/mcp-tasks.html \
    && grep -qF 'data-handoff-header="1"' apps/ui/src/components/views/PromptTimeline.svelte \
    && grep -qF 'data-prompt-timeline="1"' apps/ui/src/components/views/PromptTimeline.svelte \
    && grep -qF 'data-lb-prev="1"' apps/ui/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-next="1"' apps/ui/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-count="1"' apps/ui/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'data-lb-quote="1"' apps/ui/src/components/shared/ImageLightbox.svelte \
    && grep -qF 'client_msg_id' apps/ui/src/lib/stores/hive.svelte.ts \
    && grep -qF 'flushOutbox' apps/ui/src/lib/stores/hive.svelte.ts \
    && grep -qF 'loadOutcome(tid, true)' apps/ui/src/lib/stores/hive.svelte.ts \
    && grep -qF 'loadTimeline(' apps/ui/src/lib/stores/hive.svelte.ts \
    && grep -qF "PFX = 'hive.rp.v2.'" apps/ui/src/lib/stores/rightPanel.svelte.ts \
    && grep -qF 'supportsRightSidebar' apps/ui/src/lib/stores/rightPanel.svelte.ts \
    && grep -qF 'formatDurationCompact' apps/ui/src/lib/utils/format.ts \
    && grep -qF 'computeWallClockMs(' apps/ui/src/lib/utils/format.ts \
    && grep -qF 'isBookkeepingStep' apps/ui/src/lib/utils/steps.ts \
    && grep -qF 'cleanLabel(' apps/ui/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'outcome?.follow_up ?? task.follow_up' apps/ui/src/components/inspector/TaskDetailView.svelte \
    && grep -qF 'mergeFileWithInlineDiff' apps/ui/src/components/right-panel/FullFileDiffViewer.svelte \
    && grep -qF '.dock-wrap{' apps/ui/src/styles/app.css \
    && grep -qF '.dock-box:focus-within' apps/ui/src/components/composer/BottomDockComposer.svelte \
    && grep -qF '.kbd-hint' apps/ui/src/styles/tokens.css \
    && grep -qF '.kbd-hint, .cmdk-trigger, kbd { display: none !important; }' apps/ui/src/styles/mobile.css \
    && ! grep -qE '\.(step-out|tl-think-body)\b[^{]*\{[^}]*border(-left)?\s*:\s*[1-9]' apps/ui/src/styles/app.css apps/ui/src/components/views/PromptTimeline.svelte \
    && ! grep -rq --exclude='*.test.ts' 'Your tasks' apps/ui/src/components \
    && ! grep -rq --exclude='*.test.ts' 'Owner tasks' apps/ui/src/components \
    && ! grep -rqF 'Open Workspace view' apps/ui/src/components \
    && ! grep -rqF 'Review unread' apps/ui/src/components \
    && ! grep -rqF '/api/chat?id=0' apps/ui/src \
    && ! grep -rqF 'Waiting on #' apps/ui/src/components \
    && ! grep -rqF 'data-outcome-select-toggle' apps/ui/src \
    && ! grep -rqF 'v5-tl-replies' apps/ui/src \
    && ! grep -rqF 'v5-tl-who' apps/ui/src \
    && ! grep -rqF 'v5-row-hover-acts' apps/ui/src \
    && ! grep -rqE 'v5-sub-reply-form|v5-sub-reply-inp|v5-lead-start-composer|v5-lead-start-inp' apps/ui/src \
    && ! grep -rqE 'Machine Code|Open MachineBrowser|machine-render|InteractiveDeliverablesBar|v5-deliv-bar' apps/ui/src/components \
    && ! grep -rqF '/ ~' apps/ui/src/components \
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
