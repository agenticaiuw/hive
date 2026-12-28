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
        print("PASS: sidebar_state.test.sh (#3795/#3796, #3815/#3819/#3820, #3874, #3878, #3898, #3906, #3931)")
    }
}
SWIFT
swiftc -parse-as-library -target "$(uname -m)-apple-macos14" "$testdir"/*.swift -o "$testdir/sidebar-state-tests"
"$testdir/sidebar-state-tests"
