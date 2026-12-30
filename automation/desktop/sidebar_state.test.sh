#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ "$(uname -s)" != "Darwin" ]; then
    echo "PASS: sidebar_state.test.sh (skipped Darwin-only swiftc harness on $(uname -s))"
    exit 0
fi

testdir=$(mktemp -d)
trap 'rm -rf "$testdir"' EXIT INT TERM
for f in automation/desktop/mac/*.swift; do
    sed '/^@main$/d' "$f" > "$testdir/$(basename "$f")"
done
cat > "$testdir/SidebarStateTests.swift" <<'SWIFT'
import AppKit
import Foundation
import SwiftUI

@main
struct SidebarStateTests {
    @MainActor static func main() {
        _ = NSApplication.shared
        let suite = "hive-sidebar-state-tests-" + UUID().uuidString
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        // Mac Sidebar Context Menu: archived project filtering, path propagation, path-like slug encoding, and 1-click/confirmed archiveProject
        let archJSON = Data(#"{"projects":[{"slug":"active-mac","title":"Active Mac","path":"/Users/you/active-mac","status":"active"},{"slug":"active-vm","title":"Active VM","path":"","vm_path":"/opt/active-vm","status":"active"},{"slug":"old-zombie","title":"Old Zombie","path":"/Users/you/old-zombie","status":"archived"}],"tasks":[{"id":7951,"title":"Stale archived task","status":"done","project":"old-zombie","updated":1000}],"now":2000}"#.utf8)
        let archParsed = IdeStore.parseDashboardState(data: archJSON, prevTok: [:]), archBuilt = CalmRailModel.buildProjects(tasks: archParsed?.tasks ?? [], projects: archParsed?.projects ?? [])
        precondition(archBuilt.map(\.slug).sorted() == ["active-mac", "active-vm"] && archBuilt.first { $0.slug == "active-mac" }?.path == "/Users/you/active-mac" && archBuilt.first { $0.slug == "active-vm" }?.path == "/opt/active-vm", "buildProjects must exclude archived projects and resolve path else vmPath")
        precondition(CalmRailModel.projectLabel(for: "/Users/you/my-weird_Repo", projects: []) == "my-weird_Repo" && IdeStore.encodedProjectSlugPathSegment("/Users/you/my app") == "%2FUsers%2Fyou%2Fmy%20app" && IdeStore.encodedProjectSlugPathSegment("hive") == "hive")
        let archStore = IdeStore(defaults: defaults, startPolling: false)
        archStore.projects = [ProjectItem(slug: "busy-proj", title: "Busy Proj", path: "/Users/you/busy-proj"), ProjectItem(slug: "empty-zombie", title: "Empty Zombie", path: "/Users/you/empty-zombie")]
        archStore.tasks = [TaskItem(id: 7952, title: "Active work", status: "working", project: "busy-proj", need: "", updated: 2000)]
        archStore.selectedProject = "empty-zombie"
        archStore.archiveProject(slug: "empty-zombie", title: "empty-zombie", hasTasks: false)
        precondition(archStore.pendingArchiveProject == nil && !archStore.projects.contains { $0.slug == "empty-zombie" } && archStore.selectedProject.isEmpty && archStore.lastArchivedProjectSlug == "empty-zombie" && archStore.archivedProjectSeq == 1 && archStore.statusNote == "Archived empty-zombie.", "Empty project archive must execute immediately in 1 click")
        archStore.archiveProject(slug: "busy-proj", title: "busy-proj", hasTasks: true)
        precondition(archStore.pendingArchiveProject?.slug == "busy-proj" && archStore.projects.contains { $0.slug == "busy-proj" }, "Archiving a project with tasks must prompt for confirmation first")
        archStore.archiveProject(slug: "busy-proj", title: "busy-proj", hasTasks: true, confirm: false)
        precondition(archStore.pendingArchiveProject == nil && !archStore.projects.contains { $0.slug == "busy-proj" } && archStore.tasks.isEmpty && archStore.lastArchivedProjectSlug == "busy-proj" && archStore.archivedProjectSeq == 2 && archStore.statusNote == "Archived busy-proj.", "Confirmed archiveProject must optimistically remove project and tasks")
        // Subagent waiting-for-input UI, needs_kind classification, counts, dock badge & notification dedup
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
        let waitJSON = Data(#"{"projects":[{"slug":"alpha","title":"Alpha","path":"/Users/you/alpha","lead_agent_id":10,"subagent_owner_waiting_count":1}],"tasks":[{"id":100,"title":"Lead working","status":"working","project":"alpha","agent_id":10,"updated":5000,"needs_kind":"","subagent_owner_waiting_count":1,"subagent_waiting_count":2,"subagent_error_count":0,"waiting_subagent_ids":["3789"]},{"id":101,"title":"Lead owner wait","status":"needs","project":"alpha","agent_id":10,"updated":4000,"needs_kind":"owner","subagent_owner_waiting_count":1,"waiting_subagent_ids":["3789"]},{"id":102,"title":"Parent paused","status":"needs","project":"alpha","agent_id":10,"updated":3000,"needs_kind":"parent"},{"id":103,"title":"Harness paused","status":"needs","project":"alpha","agent_id":10,"updated":2000,"needs_kind":"harness"},{"id":104,"title":"Sec subagent","status":"needs","project":"alpha","agent_id":20,"updated":6000,"needs_kind":"parent","why":"Awaiting lead","need":"Merge first"}],"now":7000}"#.utf8)
        let waitParsed = IdeStore.parseDashboardState(data: waitJSON, prevTok: [:])!, waitProj = waitParsed.projects![0], wt100 = waitParsed.tasks!.first { $0.id == 100 }!, wt102 = waitParsed.tasks!.first { $0.id == 102 }!, wt103 = waitParsed.tasks!.first { $0.id == 103 }!
        precondition(waitProj.subagentOwnerWaitingCount == 1 && wt100.subagentOwnerWaitingCount == 1 && wt100.subagentWaitingCount == 2 && wt100.waitingSubagentIds == ["3789"] && wt100.countsAsWaiting && !wt102.countsAsWaiting && !wt103.countsAsWaiting)
        precondition(CalmRailModel.rowMeta(for: wt100, now: 7000).rightText == "1 subagent waiting" && CalmRailModel.rowMeta(for: wt102, now: 7000).rightText == "Waiting on lead" && CalmRailModel.rowMeta(for: wt103, now: 7000).rightText == "Paused by check")
        let builtWaitProj = CalmRailModel.buildProjects(tasks: waitParsed.tasks!, projects: waitParsed.projects!), builtLead = CalmRailModel.buildProjectLead(slug: "alpha", allTasks: waitParsed.tasks!, projects: waitParsed.projects!)
        precondition(builtWaitProj.first { $0.slug == "alpha" }?.waitingCount == 2 && builtLead.secondarySubagents.first { $0.taskId == 104 }?.needsKind == "parent" && builtLead.secondarySubagents.first { $0.taskId == 104 }?.why == "Awaiting lead" && IdeStore.totalOwnerWaitingBadgeCount(tasks: waitParsed.tasks!, approvalsCount: 1) == 4)
        var seenNotif = Set<String>(), seededNotif = false
        let seedBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: waitParsed.tasks!, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(seedBatch.isEmpty && seededNotif && seenNotif.contains("100:5000") && seenNotif.contains("101:4000"), "First notification sync must seed seen keys silently without spamming")
        var updatedWaitTasks = waitParsed.tasks!; updatedWaitTasks[0].updated = 9999
        let freshBatch = IdeStore.ownerWaitingNotificationCandidates(tasks: updatedWaitTasks, approvals: [], seen: &seenNotif, seeded: &seededNotif)
        precondition(freshBatch.count == 1 && freshBatch[0].key == "100:9999" && freshBatch[0].subagentId == "3789", "Newly updated owner-waiting subagent must emit one notification keyed by taskId:updated")
        // Empty project session request body preserves cloud vs local project/folder payload
        let emptyProjs = [ProjectItem(slug: "empty-local", title: "Empty Local", path: "/Users/you/empty-local"), ProjectItem(slug: "empty-cloud", title: "Empty Cloud", path: "", vmPath: "/opt/empty-cloud")]
        let emptyCloudBody = IdeStore.newSessionRequestBody(prompt: "Start cloud work", project: "empty-cloud", folder: "", provider: "claude", model: "", effort: "", mode: "build", onMac: false, workspaceTransferred: false, clientMsgId: "cid-878"), emptyLocalBody = IdeStore.newSessionRequestBody(prompt: "Start local work", project: "empty-local", folder: "/Users/you/empty-local", provider: "claude", model: "", effort: "", mode: "build", onMac: true, workspaceTransferred: false, clientMsgId: "cid-879")
        precondition((emptyCloudBody["project"] as? String) == "empty-cloud" && (emptyCloudBody["folder"] as? String) == "" && (emptyCloudBody["edit_on_device"] as? Bool) == false && (emptyLocalBody["project"] as? String) == "empty-local" && (emptyLocalBody["folder"] as? String) == "/Users/you/empty-local" && (emptyLocalBody["edit_on_device"] as? Bool) == true)
        // Home Ready to review selection, formatting, cap, and global 1-click Mark all read
        let rNow: Int64 = 1_000_000, rTasks: [TaskItem] = [TaskItem(id: 8741, title: "[done] Ship auth fix", status: "done", project: "empty-local", need: "", updated: rNow - 120_000, reviewedAt: 0), TaskItem(id: 8742, title: "Already reviewed", status: "done", project: "empty-local", need: "", updated: rNow - 60_000, reviewedAt: rNow - 30_000), TaskItem(id: 8743, title: "Owner completed", status: "done", project: "empty-local", need: "", updated: rNow - 60_000, reviewedAt: 0, assignee: "owner"), TaskItem(id: 8744, title: "Index My Life (Incremental Sync)", status: "done", project: "", need: "", updated: rNow - 30_000, reviewedAt: 0), TaskItem(id: 8745, title: "Child subagent done", status: "done", project: "empty-local", need: "", updated: rNow - 10_000, parentTaskId: 8741, reviewedAt: 0), TaskItem(id: 8746, title: "Newest unread report", status: "done", project: "", need: "", updated: rNow - 60_000, reviewedAt: 0)]
        let rList = CalmRailModel.homeReadyToReviewTasks(from: rTasks, projects: emptyProjs), rRight = CalmRailModel.homeReadyToReviewRightText(for: rTasks[0], now: rNow, projects: emptyProjs)
        precondition(CalmRailModel.homeReadyToReviewCap == 6 && rList.map(\.id) == [8746, 8741] && rRight == "empty-local, 2m" && !rRight.contains("·"))
        let globalMarStore = IdeStore(defaults: defaults, startPolling: false); globalMarStore.now = rNow; globalMarStore.projects = [ProjectItem(slug: "empty-local", title: "Empty Local", path: "/Users/you/empty-local", doneCount: 1, unreadDoneCount: 1)]; globalMarStore.tasks = [rTasks[0], rTasks[5]]; globalMarStore.markAllDoneTasksRead(nowMs: rNow + 1000)
        precondition(CalmRailModel.homeReadyToReviewTasks(from: globalMarStore.tasks, projects: globalMarStore.projects).isEmpty && globalMarStore.projects[0].unreadDoneCount == 0)
        // Stable sidebar ordering: shift ONLY on new task outcomes (then createdAt, then title/label)
        let orderJSON = Data(#"{"projects":[{"slug":"proj-a","title":"Proj A","path":"/tmp/proj-a","last_outcome_at":1000,"created_at":500},{"slug":"proj-b","title":"Proj B","path":"/tmp/proj-b","last_outcome_at":5000,"created_at":100}],"tasks":[{"id":9101,"title":"Wait no outcome","status":"needs","project":"proj-a","agent_id":1,"updated":99999,"at":500},{"id":9102,"title":"Done old outcome","status":"done","project":"proj-b","agent_id":2,"updated":2000,"at":100,"outcome_at":5000}],"now":100000}"#.utf8)
        let orderParsed = IdeStore.parseDashboardState(data: orderJSON, prevTok: [:])!
        precondition(orderParsed.projects![0].lastOutcomeAt == 1000 && orderParsed.projects![0].createdAt == 500 && orderParsed.tasks![1].outcomeAt == 5000 && orderParsed.tasks![1].at == 100)
        precondition(CalmRailModel.buildProjects(tasks: orderParsed.tasks!, projects: orderParsed.projects!).map(\.slug) == ["proj-b", "proj-a"] && CalmRailModel.buildProjectAgents(orderParsed.tasks!, projects: orderParsed.projects!).agents.map(\.representative.id) == [9102, 9101] && TaskItem(id: 9103, title: "Done fallback", status: "done", project: "proj-a", need: "", updated: 4000, completedAt: 3200).effectiveOutcomeAt == 3200)
        // Transfer to Hive must NOT appear on Hive-managed sessions
        let hiveWorker = TaskItem(id: 9201, title: "Worker", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 50, agentRole: "worker", sessionIsExternal: true), hiveSub = TaskItem(id: 9202, title: "Sub", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 51, agentRole: "subagent", sessionIsExternal: true), hiveOrch = TaskItem(id: 9203, title: "Orch", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 52, agentRole: "orchestrator", sessionIsExternal: true), hiveBound = TaskItem(id: 9204, title: "Bound", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 53, agentRole: "external", sessionIsExternal: false), trueExt = TaskItem(id: 9205, title: "Ext", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 54, agentRole: "external", sessionIsExternal: true), unboundExt = TaskItem(id: 9206, title: "Unbound", status: "working", project: "proj-a", need: "", updated: 1, mode: "external", agentId: 0, agentRole: "external")
        precondition(!hiveWorker.isExternalSession && !hiveSub.isExternalSession && !hiveOrch.isExternalSession && !hiveBound.isExternalSession && CalmRailModel.transferButtonLabel(for: hiveWorker) == nil && CalmRailModel.transferButtonLabel(for: hiveBound) == nil && trueExt.isExternalSession && unboundExt.isExternalSession && CalmRailModel.transferButtonLabel(for: trueExt) == "Transfer to Hive")
        // Optimistic read guard must reconcile BOTH tasks and projects[i].unreadDoneCount across stale polls
        let readSyncStore = IdeStore(defaults: defaults, startPolling: false); readSyncStore.now = 10_000; readSyncStore.projects = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 1, unreadDoneCount: 1)]; readSyncStore.tasks = [TaskItem(id: 9301, title: "Done task", status: "done", project: "/Users/you/hive", need: "", updated: 5_000, reviewedAt: 0)]
        readSyncStore.markPanelTaskReadImmediately(9301, persist: false, nowMs: 10_000)
        var staleTasks1 = [TaskItem(id: 9301, title: "Done task", status: "done", project: "/Users/you/hive", need: "", updated: 5_000, reviewedAt: 0)], staleProjs1 = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 1, unreadDoneCount: 1)]
        readSyncStore.applyOptimisticReadState(to: &staleTasks1, projects: &staleProjs1, nowMs: 13_000)
        precondition(readSyncStore.projects[0].unreadDoneCount == 0 && !IdeStore.isPanelTaskUnread(readSyncStore.tasks[0]) && !IdeStore.isPanelTaskUnread(staleTasks1[0]) && staleProjs1[0].unreadDoneCount == 0)
        let marSyncStore = IdeStore(defaults: defaults, startPolling: false); marSyncStore.now = 20_000; marSyncStore.projects = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 2)]; marSyncStore.tasks = [TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 0), TaskItem(id: 9303, title: "Done B", status: "done", project: "hive", need: "", updated: 16_000, reviewedAt: 0)]
        marSyncStore.markAllDoneTasksRead(projectSlug: "hive", nowMs: 20_000)
        var staleTasks2 = [TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 0), TaskItem(id: 9303, title: "Done B", status: "done", project: "hive", need: "", updated: 16_000, reviewedAt: 0)], staleProjs2 = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 2)]
        marSyncStore.applyOptimisticReadState(to: &staleTasks2, projects: &staleProjs2, nowMs: 23_000)
        precondition(staleTasks2.allSatisfy { !IdeStore.isPanelTaskUnread($0) } && staleProjs2[0].unreadDoneCount == 0)
        marSyncStore.recordOptimisticUnread(9302, nowMs: 24_000)
        var staleReadTasks = [TaskItem(id: 9302, title: "Done A", status: "done", project: "hive", need: "", updated: 15_000, reviewedAt: 15_000)], staleReadProjs = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", doneCount: 2, unreadDoneCount: 0)]
        marSyncStore.applyOptimisticReadState(to: &staleReadTasks, projects: &staleReadProjs, nowMs: 25_000)
        precondition(IdeStore.isPanelTaskUnread(staleReadTasks[0]) && staleReadProjs[0].unreadDoneCount == 1)
        // Approval HUD context parsing (project/folder/agent_name/purpose) + Open task overlay sequence trigger
        let aprCtxJSON = Data(#"{"approvals":[{"id":"apr-ctx-1","task_id":77,"agent_id":9,"tool":"shell","action":"git_push","summary":"Push Git commits to remote (origin main)","target_app":"Antigravity","target_url":"","status":"pending","task_title":"Release v2","detail":"git push origin main","project":"acme-web","folder":"/Users/you/acme-web","agent_name":"lead-mac","purpose":"Publish release tag to origin"},{"id":"apr-ctx-2","task_id":78,"agent_id":10,"tool":"shell","action":"destructive_shell","summary":"Delete folder permanently","target_app":"Claude Code","target_url":"","status":"pending","task_title":"","detail":"rm -rf dist","project":"","folder":"/Users/you/mobile-kit","agent_name":"ios-worker","purpose":"Delete folder permanently"},{"id":"apr-ctx-3","task_id":0,"agent_id":0,"tool":"browser","action":"publish_action","summary":"Publish post","target_app":"Safari","target_url":"","status":"pending","task_title":"","detail":"","project":"","folder":"","agent_name":"","purpose":""}],"now":30000}"#.utf8)
        let aprCtx = IdeStore.parseDashboardState(data: aprCtxJSON, prevTok: [:])!.approvals!
        precondition(aprCtx.count == 3 && aprCtx[0].project == "acme-web" && aprCtx[0].folder == "/Users/you/acme-web" && aprCtx[0].agentName == "lead-mac" && aprCtx[0].purpose == "Publish release tag to origin", "parseDashboardState must parse approval project, folder, agent_name, and purpose")
        precondition(aprCtx[0].contextProjectLabel == "acme-web" && aprCtx[0].contextSubjectLabel == "Release v2" && aprCtx[0].cleanPurpose == "Publish release tag to origin")
        precondition(aprCtx[1].contextProjectLabel == "mobile-kit" && aprCtx[1].contextSubjectLabel == "ios-worker" && aprCtx[1].cleanPurpose.isEmpty, "Approval fallback must derive folder basename, fall back to agentName, and deduplicate purpose matching summary")
        precondition(aprCtx[2].contextProjectLabel == "Safari" && aprCtx[2].contextSubjectLabel.isEmpty && aprCtx[2].cleanPurpose.isEmpty)
        let overlayStore = IdeStore(defaults: defaults, startPolling: false)
        overlayStore.requestOpenTaskOverlay(0)
        precondition(overlayStore.openTaskOverlaySeq == 0 && overlayStore.openTaskOverlayId == 0)
        overlayStore.requestOpenTaskOverlay(77)
        precondition(overlayStore.openTaskOverlaySeq == 1 && overlayStore.openTaskOverlayId == 77)
        overlayStore.requestOpenTaskOverlay(77)
        precondition(overlayStore.openTaskOverlaySeq == 2 && overlayStore.openTaskOverlayId == 77, "requestOpenTaskOverlay must increment sequence even when reopening the same task ID")
        // Quote Cmd+E monitor + selection across links + keeping open structured question cards on free-text follow-up
        let rtv = ReplyTextView(frame: NSRect(x: 0, y: 0, width: 420, height: 120))
        rtv.textContainer?.widthTracksTextView = true; rtv.textContainer?.heightTracksTextView = false
        rtv.textStorage?.setAttributedString(UnifiedMarkdownBuilder.build("See [Models.swift](Models.swift) and verify Cmd+E quoting across links.", baseDir: "/tmp", projectSlug: "hive"))
        rtv.setSelectedRange(NSRange(location: 4, length: 34))
        var quotedText = ""
        rtv.onQuote = { quotedText = $0 }
        ReplyTextView.active = rtv
        let selR = rtv.selectionRect()
        precondition(!selR.isEmpty && selR.width >= 4 && selR.height >= 14, "ReplyTextView.selectionRect must return non-empty rect across link runs: \(selR)")
        precondition(QuoteFloatingPanel.shared.handleCommandE() && quotedText.contains("Models.swift") && rtv.selectedRange().length == 0, "QuoteFloatingPanel.handleCommandE must quote selected text across links and clear selection: \(quotedText)")
        let plainNeeds = TaskItem(id: 941, title: "Need input", status: "needs", project: "hive", need: "Reply", updated: 100)
        var optNeeds = TaskItem(id: 942, title: "Pick option", status: "needs", project: "hive", need: "Choose", updated: 100); optNeeds.clarifyOptions = [ClarifyOption(index: 0, label: "Option A", detail: "", recommended: true)]
        var fieldNeeds = TaskItem(id: 943, title: "Fill form", status: "needs", project: "hive", need: "Form", updated: 100); fieldNeeds.clarifyFields = [ClarifyField(id: "k", label: "Key", kind: "text", options: [], defaultValue: "", placeholder: "", hint: "", required: true)]
        var qNeeds = TaskItem(id: 944, title: "Question card", status: "needs", project: "hive", need: "Answer", updated: 100); qNeeds.question = "Which region?"
        precondition(IdeStore.shouldOptimisticallyClearWaitingOnFreeText(plainNeeds) && !IdeStore.shouldOptimisticallyClearWaitingOnFreeText(optNeeds) && !IdeStore.shouldOptimisticallyClearWaitingOnFreeText(fieldNeeds) && !IdeStore.shouldOptimisticallyClearWaitingOnFreeText(qNeeds), "Free-text follow-up must preserve open clarify/question cards")
        // Canonical server waiting counts: Home badge == exact sum of sidebar Projects + standalone Sessions ALWAYS, excluding archived projects & owner tasks
        let canonJSON = Data(#"{"projects":[{"slug":"p1","title":"P1","path":"/Users/you/p1","status":"active","waiting_count":2},{"slug":"p2","title":"P2","path":"/Users/you/p2","status":"active","waiting_count":1},{"slug":"p-arch","title":"Archived","path":"/Users/you/p-arch","status":"archived","waiting_count":5}],"tasks":[{"id":9501,"title":"P1 wait","status":"needs","project":"p1","need":"Reply","updated":1000},{"id":9502,"title":"Solo wait","status":"needs","project":"","agent_id":77,"need":"Confirm","updated":1100},{"id":9503,"title":"Personal owner task","status":"open","project":"p1","assignee":"owner","need":"","updated":1200},{"id":9504,"title":"Archived wait","status":"needs","project":"p-arch","need":"Ignore","updated":1300}],"now":2000}"#.utf8)
        let canonParsed = IdeStore.parseDashboardState(data: canonJSON, prevTok: [:])!
        let canonProjs = CalmRailModel.buildProjects(tasks: canonParsed.tasks!, projects: canonParsed.projects!)
        let canonFolderProjs = CalmRailModel.buildFolderProjects(tasks: canonParsed.tasks!, projects: canonParsed.projects!)
        let canonSolo = CalmRailModel.buildStandaloneSessions(tasks: canonParsed.tasks!, projects: canonParsed.projects!)
        let canonSum = canonFolderProjs.reduce(0) { $0 + $1.waitingCount } + canonSolo.reduce(0) { $0 + $1.waitingCount }
        precondition(canonProjs.first { $0.slug == "p1" }?.waitingCount == 2 && canonProjs.first { $0.slug == "p2" }?.waitingCount == 1 && !canonProjs.contains { $0.slug == "p-arch" }, "Server waiting_count must drive sidebar projects and exclude archived")
        precondition(CalmRailModel.homeWaitingBadgeCount(folderProjects: canonFolderProjs, standaloneSessions: canonSolo) == canonSum && canonSum == 4, "Home waiting badge must ALWAYS equal exact sum of sidebar Projects + standalone Sessions: \(canonSum)")
        precondition(!canonParsed.tasks!.first { $0.id == 9503 }!.countsAsWaiting, "Personal assignee=owner tasks must never count as waiting")
        // Optimistic waiting clear decrements project serverWaitingCount too
        let optStore = IdeStore(defaults: defaults, startPolling: false); optStore.projects = canonParsed.projects!; optStore.tasks = canonParsed.tasks!
        let g0 = optStore.stateMutationGen
        _ = optStore.markWaitingClearedOptimistically(taskIds: [9501], nowMs: 2500)
        var nextCanonTasks = canonParsed.tasks!, nextCanonApprovals: [ApprovalItem] = [], nextCanonProjs = canonParsed.projects!
        optStore.applyOptimisticWaitingState(to: &nextCanonTasks, approvals: &nextCanonApprovals, projects: &nextCanonProjs, requestGen: g0, nowMs: 2600)
        precondition(nextCanonProjs.first { $0.slug == "p1" }?.serverWaitingCount == 1, "Optimistic waiting clear must decrement serverWaitingCount during stale polls")
        // Live Right-Panel Subagent auto-poll gating, server completion merge, live 1-line activity preview, and failover dedup
        let liveWorkingSub = SubagentItem(["id": "task:5001", "name": "Build Worker", "status": "working", "activity": "Running suite", "updated": 100_000, "task_id": 5001])
        let doneSub5000 = SubagentItem(["id": "task:5002", "name": "Finished Worker", "status": "done", "updated": 100_000, "task_id": 5002])
        precondition(IdeStore.shouldAutoPollInspectedSubagent(rightPanelOpen: true, activeTabKind: .subagent, sub: liveWorkingSub), "Open .subagent tab inspecting working subagent must auto-poll")
        precondition(IdeStore.shouldAutoPollInspectedSubagent(rightPanelOpen: true, activeTabKind: .subagents, sub: liveWorkingSub), "Open .subagents tab inspecting working subagent must auto-poll")
        precondition(!IdeStore.shouldAutoPollInspectedSubagent(rightPanelOpen: false, activeTabKind: .subagent, sub: liveWorkingSub), "Closed right panel must not auto-poll")
        precondition(!IdeStore.shouldAutoPollInspectedSubagent(rightPanelOpen: true, activeTabKind: .file, sub: liveWorkingSub), "File tab must not auto-poll subagent")
        precondition(!IdeStore.shouldAutoPollInspectedSubagent(rightPanelOpen: true, activeTabKind: .subagent, sub: doneSub5000), "Completed subagent must stop auto-polling")
        let mergedFinished = IdeStore.mergedSubagentFromServer(liveWorkingSub, payload: ["status": "done", "summary": "All tests green", "updated": 166_000])
        precondition(!mergedFinished.isWorking && mergedFinished.status == "done" && mergedFinished.summary == "All tests green" && mergedFinished.updated == 166_000, "mergedSubagentFromServer must immediately flip completed subagent out of working")
        let liveEntries: [ChatEntry] = [ChatEntry(id: 1, who: "tool", text: "node --test suite.mjs", at: 108_000)]
        let actLine = SubagentHistoryBody.liveActivityLine(from: liveEntries, sub: liveWorkingSub, nowMs: 110_000)
        precondition(actLine == "Working — node --test suite.mjs (2s ago)" && !actLine.contains("·"), "liveActivityLine must surface latest tool + relative age with zero middle dots: \(actLine)")
        let thinkLine = SubagentHistoryBody.liveActivityLine(from: [ChatEntry(id: 2, who: "thinking", text: "Checking diff", at: 105_000)], sub: liveWorkingSub, nowMs: 110_000)
        precondition(thinkLine == "Working — Thinking (5s ago)", "liveActivityLine must surface Thinking + age: \(thinkLine)")
        precondition(SubagentHistoryBody.shouldSuppressConsecutiveFailover(previousNote: "Switched to Codex", nextNote: "Switched to Codex") && !SubagentHistoryBody.shouldSuppressConsecutiveFailover(previousNote: "Switched to Codex", nextNote: "Switched to Claude"))
        // Deduplicate Needs attention copy above red card + collapse raw subagent delegation prompt wall behind Instructions
        let errNeedsTask = TaskItem(id: 5020, title: "Fix build", status: "needs", project: "p1", need: "Retry with alternate provider", updated: 2000, why: "Provider quota reached", needsIsError: true)
        let errWithCard = TaskOutcomeWorkspaceView.waitingDisplay(item: errNeedsTask, detail: nil, isLoading: false, hasInlineErrorCard: true)
        let errNoCard = TaskOutcomeWorkspaceView.waitingDisplay(item: errNeedsTask, detail: nil, isLoading: false, hasInlineErrorCard: false)
        precondition(errWithCard.showWhy.isEmpty && errWithCard.showNeed.isEmpty && errNoCard.showWhy == "Provider quota reached" && errNoCard.showNeed == "Retry with alternate provider", "InlineNeedsErrorCard must suppress duplicate Context/Waiting on sections above it: \(errWithCard)")
        precondition(SubagentHistoryBody.isDelegationPrompt("You own task #99.\n### 1. Inspect\nVerify files.", who: "owner", isFirstEntry: true) && !SubagentHistoryBody.isDelegationPrompt("Please rerun tests", who: "owner", isFirstEntry: false), "Raw subagent delegation prompt must collapse behind Instructions while short replies stay expanded")
        // Right Panel New-Tab-only Back button state, returnRightPanelTabToNewTab, direct-open isolation, and legacy decode safety
        let legacyTabData = Data(#"[{"id":"builtin:files","kind":"files","title":"Files","closable":true,"target":"","url":"","subId":"","taskId":0,"projectSlug":"demo"}]"#.utf8)
        let decodedLegacy = try! JSONDecoder().decode([RightPanelTabItem].self, from: legacyTabData)
        precondition(decodedLegacy.count == 1 && decodedLegacy[0].id == "builtin:files" && decodedLegacy[0].fromNewTab == false, "Persisted RightPanelTabItem without fromNewTab must decode safely as false")
        let rpStore = IdeStore(defaults: defaults, startPolling: false)
        rpStore.projects = [ProjectItem(slug: "demo", title: "Demo", path: "/tmp/demo")]
        rpStore.setRightPanelScope("proj:demo", projectSlug: "demo")
        let em0 = rpStore.openEmptyTab(projectSlug: "demo")
        let filesFromNew = rpStore.replaceRightPanelTab(id: em0.id, with: RightPanelTabItem(id: "builtin:files", kind: .files, title: "Files", projectSlug: "demo", fromNewTab: true))
        precondition(filesFromNew.kind == .files && filesFromNew.fromNewTab == true, "Tab launched from New Tab must carry fromNewTab == true")
        rpStore.returnRightPanelTabToNewTab(id: filesFromNew.id, projectSlug: "demo")
        precondition(rpStore.activeRightPanelTab?.kind == .empty && rpStore.activeRightPanelTab?.title == "New Tab" && rpStore.activeRightPanelTab?.fromNewTab == false, "returnRightPanelTabToNewTab must replace tab in-place with New Tab")
        let em1 = rpStore.activeRightPanelTab!
        let subHit = SubagentItem(["id": "sub-5332", "name": "Worker", "status": "working", "task_id": 5332])
        rpStore.inspectedSubagent = subHit
        let subFromNew = rpStore.replaceRightPanelTab(id: em1.id, with: RightPanelTabItem(id: "sub:sub-5332", kind: .subagent, title: "Worker", subId: "sub-5332", taskId: 5332, projectSlug: "demo", fromNewTab: true))
        precondition(subFromNew.fromNewTab == true)
        rpStore.returnRightPanelTabToNewTab(id: subFromNew.id, projectSlug: "demo")
        precondition(rpStore.activeRightPanelTab?.kind == .empty && rpStore.inspectedSubagent == nil, "returnRightPanelTabToNewTab must clear inspectedSubagent when it belonged to that tab")
        let directSub = rpStore.openSubagentTab(subId: "sub-5332", title: "Worker", taskId: 5332, projectSlug: "demo")
        let directBrowser = rpStore.openBrowserTab(url: "https://example.com", projectSlug: "demo")
        let directFile = rpStore.openFileTab(path: "/tmp/demo/README.md", projectSlug: "demo")
        let directBuiltIn = rpStore.openBuiltInTab(kind: .files, projectSlug: "demo")
        precondition(directSub.fromNewTab == false && directBrowser.fromNewTab == false && directFile?.fromNewTab == false && directBuiltIn.fromNewTab == false, "Direct openFileTab/openSubagentTab/openBrowserTab/openBuiltInTab must keep fromNewTab == false")
        let em2 = rpStore.openEmptyTab(projectSlug: "demo")
        let reusedFiles = rpStore.replaceRightPanelTab(id: em2.id, with: RightPanelTabItem(id: "builtin:files", kind: .files, title: "Files", projectSlug: "demo", fromNewTab: true))
        precondition(reusedFiles.fromNewTab == true, "replaceRightPanelTab must propagate fromNewTab when reusing an existing tab from New Tab")
        // Strict same-project and standalone-session isolation for Task Detail left/right stepper, Cmd+Shift+U, and adjacent prefetch
        let navProjs = [ProjectItem(slug: "hive", title: "Hive", path: "/Users/you/hive", leadAgentId: 10), ProjectItem(slug: "alpha", title: "Alpha", path: "/Users/you/alpha", leadAgentId: 20)]
        var navTasks: [TaskItem] = [
            TaskItem(id: 6101, title: "H1", status: "done", project: "/Users/you/hive", need: "", updated: 4000, agentId: 10, reviewedAt: 0),
            TaskItem(id: 6102, title: "H2", status: "done", project: "hive", need: "", updated: 7000, agentId: 10, reviewedAt: 0),
            TaskItem(id: 6103, title: "H Read", status: "done", project: "hive", need: "", updated: 8000, agentId: 10, reviewedAt: 8000),
            TaskItem(id: 6110, title: "A1", status: "needs", project: "alpha", need: "Approve", updated: 6500, agentId: 20, reviewedAt: 0),
            TaskItem(id: 6111, title: "A2", status: "done", project: "alpha", need: "", updated: 5000, agentId: 20, reviewedAt: 0),
            TaskItem(id: 6150, title: "Solo A1", status: "done", project: "", need: "", updated: 6800, agentId: 50, reviewedAt: 0),
            TaskItem(id: 6151, title: "Solo A2", status: "done", project: "general", need: "", updated: 5500, agentId: 50, reviewedAt: 0),
            TaskItem(id: 6160, title: "Solo B1", status: "done", project: "", need: "", updated: 7500, agentId: 60, reviewedAt: 0),
        ]
        var unav = UnreadReviewSession()
        unav.open(6102, tasks: navTasks, projects: navProjs, project: "hive")
        let snapHStart = unav.snapshot(tid: 6102, tasks: navTasks, projects: navProjs)
        precondition(unav.queue == [6102, 6101] && snapHStart.position == 1 && snapHStart.total == 2 && snapHStart.prevId == nil && snapHStart.nextId == 6101, "Named project stepper must only include current project tasks (including canonical path aliases)")
        precondition(unav.step(-1, from: 6102, tasks: navTasks, projects: navProjs) == nil, "Left arrow must stop at first task in project")
        navTasks[1].reviewedAt = 9000
        precondition(unav.step(1, from: 6102, tasks: navTasks, projects: navProjs) == 6101, "Right arrow must step to next task in same project")
        let snapHEnd = unav.snapshot(tid: 6101, tasks: navTasks, projects: navProjs)
        precondition(snapHEnd.position == 2 && snapHEnd.total == 2 && snapHEnd.prevId == 6102 && snapHEnd.nextId == nil, "Right arrow must disable at last task in project")
        precondition(unav.step(1, from: 6101, tasks: navTasks, projects: navProjs) == nil, "Right arrow must never jump to alpha at end of hive")
        navTasks.append(TaskItem(id: 6199, title: "New Alpha", status: "done", project: "alpha", need: "", updated: 9500, agentId: 20, reviewedAt: 0))
        unav.sync(navTasks, navProjs)
        precondition(unav.queue == [6102, 6101], "Sync must never append newly arrived unread tasks from another project")
        navTasks.append(TaskItem(id: 6198, title: "New Hive", status: "done", project: "hive", need: "", updated: 9600, agentId: 10, reviewedAt: 0))
        unav.sync(navTasks, navProjs)
        precondition(unav.queue == [6102, 6101, 6198] && unav.step(1, from: 6101, tasks: navTasks, projects: navProjs) == 6198, "Sync must append newly arrived same-project unread task")
        // Opening a read task when current project has 0 unread must not fall back to another project
        navTasks[0].reviewedAt = 9700; navTasks[navTasks.count - 1].reviewedAt = 9700
        unav.reset(); unav.open(6103, tasks: navTasks, projects: navProjs, project: "hive")
        let snapEmpty = unav.snapshot(tid: 6103, tasks: navTasks, projects: navProjs)
        precondition(unav.queue.isEmpty && snapEmpty.total == 0 && snapEmpty.prevId == nil && snapEmpty.nextId == nil, "Read task in project with 0 unread must not jump to another project")
        precondition(UnreadReviewSession.firstUnreadId(tasks: navTasks, projects: navProjs, project: "hive") == nil, "Cmd+Shift+U inside hive with 0 unread must not jump to alpha")
        precondition(navTasks[5].groupKey == "a50" && UnreadReviewSession.firstUnreadId(tasks: navTasks, projects: navProjs, project: "", agentKey: "a50") == 6150, "Cmd+Shift+U inside standalone session must stay in that session")
        precondition(UnreadReviewSession.firstUnreadId(tasks: navTasks, projects: navProjs, project: "") == 6199, "Cmd+Shift+U on Home picks newest unread overall")
        // Opening a task from Home (empty project/agentKey) still locks stepper strictly to that task's canonical project
        unav.reset(); unav.open(6110, tasks: navTasks, projects: navProjs, project: "", agentKey: "")
        precondition(unav.queue == [6199, 6110, 6111] && !unav.queue.contains(6150) && !unav.queue.contains(6160), "Home-opened task must scope stepper strictly to active task project")
        // Standalone session isolation: opening task in a:50 steps only within a:50, never into a:60 or named projects
        unav.reset(); unav.open(6150, tasks: navTasks, projects: navProjs, project: "", agentKey: "")
        precondition(unav.queue == [6150, 6151] && unav.step(1, from: 6150, tasks: navTasks, projects: navProjs) == 6151 && unav.step(1, from: 6151, tasks: navTasks, projects: navProjs) == nil, "Standalone session stepper must stay strictly in same standalone session")
        // Adjacent outcome prefetch stays strictly same-project
        let adjIds = CalmRailModel.adjacentPrefetchTaskIds(around: 6102, allTasks: navTasks, projects: navProjs)
        precondition(!adjIds.contains(6110) && !adjIds.contains(6111) && !adjIds.contains(6199) && !adjIds.contains(6150), "adjacentPrefetchTaskIds must never prefetch cross-project tasks: \(adjIds)")
        // Right side panel collapse/toggle shortcuts: ⌘⌥B, ⌘\, ⌘⌥S match; ⌘J (Terminal), ⌘⇧\, ⌘B, ⌘S, bare keys rejected; route gating verified
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 11, characters: "b", modifiers: [.command, .option]), "⌘⌥B must toggle right panel")
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 0, characters: "∫", modifiers: [.command, .option]), "macOS Option-B glyph ∫ with ⌘⌥ must toggle right panel")
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 42, characters: "\\", modifiers: [.command]), "⌘\\ must toggle right panel")
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 42, characters: "", modifiers: [.command]), "⌘ + Backslash keyCode 42 must toggle right panel")
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 1, characters: "s", modifiers: [.command, .option]), "⌘⌥S must toggle right panel")
        precondition(CalmRailModel.isToggleRightPanelShortcut(keyCode: 0, characters: "ß", modifiers: [.command, .option]), "macOS Option-S glyph ß with ⌘⌥ must toggle right panel")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 38, characters: "j", modifiers: [.command]), "⌘J must stay reserved for Terminal")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 42, characters: "\\", modifiers: [.command, .shift]), "⌘⇧\\ must not toggle right panel")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 11, characters: "b", modifiers: [.command]), "⌘B must not toggle right panel")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 1, characters: "s", modifiers: [.command]), "⌘S must not toggle right panel")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 11, characters: "b", modifiers: [.command, .shift]), "⌘⇧B must not toggle right panel")
        precondition(!CalmRailModel.isToggleRightPanelShortcut(keyCode: 42, characters: "\\", modifiers: []), "Bare \\ must not toggle right panel")
        precondition(CalmRailModel.showsRightPanel(for: .project("hive"), overlayTaskId: nil) && CalmRailModel.showsRightPanel(for: .agent("a10", 1), overlayTaskId: nil) && CalmRailModel.showsRightPanel(for: .task(1), overlayTaskId: nil) && CalmRailModel.showsRightPanel(for: .home, overlayTaskId: 1) && !CalmRailModel.showsRightPanel(for: .home, overlayTaskId: nil) && !CalmRailModel.showsRightPanel(for: .addons, overlayTaskId: nil), "Right panel shortcuts must only activate on project/session/task/overlay routes, never Home or Add-ons")
        // Linked task URLs (hive://task/<id> & hive://tasks/<id>): parsing, markdown linking, overlay nav trigger, and cross-project unread re-scoping
        precondition(IdeStore.parseHiveTaskTarget("hive://task/123")?.taskId == 123 && IdeStore.parseHiveTaskTarget("hive://task/123")?.logId == 0)
        precondition(IdeStore.parseHiveTaskTarget("hive://tasks/456/")?.taskId == 456 && IdeStore.parseHiveTaskTarget("hive://tasks/456/?foo=1&log=9#top")?.logId == 9)
        precondition(IdeStore.parseHiveTaskTarget("HIVE://TASKS/789#sec")?.taskId == 789 && IdeStore.parseHiveTaskTarget("hive://task/0") == nil && IdeStore.parseHiveTaskTarget("hive://task-view/123") == nil)
        let taskLinkStore = IdeStore(defaults: defaults, startPolling: false)
        taskLinkStore.openHiveTarget("hive://task/123")
        precondition(taskLinkStore.notificationNavSeq == 1 && taskLinkStore.notificationNavTaskId == 123 && taskLinkStore.notificationNavSubagentId.isEmpty && taskLinkStore.selectedChat == 123 && taskLinkStore.focusLogId == 0, "openHiveTarget hive://task/<id> must trigger Task Detail overlay nav")
        taskLinkStore.openHiveTarget("hive://tasks/456?log=9")
        precondition(taskLinkStore.notificationNavSeq == 2 && taskLinkStore.notificationNavTaskId == 456 && taskLinkStore.selectedChat == 456 && taskLinkStore.focusLogId == 9, "openHiveTarget hive://tasks/<id>?log= must trigger Task Detail overlay nav and preserve log focus")
        taskLinkStore.openHiveTarget("hive://task/456/")
        precondition(taskLinkStore.notificationNavSeq == 3 && taskLinkStore.notificationNavTaskId == 456 && taskLinkStore.focusLogId == 0, "re-clicking same task link must still increment notificationNavSeq")
        let mdTaskAttr = UnifiedMarkdownBuilder.build("See [Alpha](hive://task/123), [Beta](hive://tasks/456), `hive://tasks/789`, and hive://task/321.", baseDir: "/tmp", projectSlug: "hive")
        var mdTaskLinks: [String] = []
        mdTaskAttr.enumerateAttribute(.link, in: NSRange(location: 0, length: mdTaskAttr.length)) { val, _, _ in if let u = (val as? URL)?.absoluteString { mdTaskLinks.append(u) } }
        precondition(mdTaskLinks == ["hive://task/123", "hive://tasks/456", "hive://task/789", "hive://task/321"], "UnifiedMarkdownBuilder must link markdown, code, and bare hive://task(s)/<id> targets: \(mdTaskLinks)")
        unav.reset(); unav.open(6102, tasks: navTasks, projects: navProjs, project: "hive")
        unav.open(6110, tasks: navTasks, projects: navProjs, project: "alpha")
        precondition(unav.queue == [6199, 6110, 6111], "Switching overlay task across projects must re-scope unread stepper strictly to target project")
        print("PASS: sidebar_state.test.sh (sidebar menu, subagent wait, ready-to-review, empty project, ordering, transfer, read sync, approval context, overlay nav, quote Cmd+E, clarify guard, canonical counts, live subagent refresh, needs-error dedup, collapsed instructions, right-panel fromNewTab, same-project task stepper isolation, right-panel shortcuts, linked task navigation)")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/sidebar-state-tests"
"$testdir/sidebar-state-tests"
