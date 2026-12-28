import Foundation

struct ParsedDashboardState {
    let rules: [RuleItem]?
    let projects: [ProjectItem]?
    let tasks: [TaskItem]?
    let approvals: [ApprovalItem]?
    let approvalPolicies: [ApprovalPolicyItem]?
    let autonomyMode: String?
    let objects: [ObjectItem]?
    let apps: [AppItem]?
    let nodes: [NodeItem]?
    let alwaysOnAgents: [AlwaysOnAgent]?
    let specialists: [SpecialistItem]?
    let planning: Bool
    let planningFolders: Set<String>
    let now: Int64
}

extension IdeStore {
    nonisolated static func parseDashboardState(data: Data, prevTok: [Int: Int]) -> ParsedDashboardState? {
        guard let v = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
        let rules: [RuleItem]? = (v["rules"] as? [[String: Any]]).map { rs in
            rs.filter { ($0["active"] as? Int ?? 1) != 0 }.map(RuleItem.parse)
        }
        let projects: [ProjectItem]? = (v["projects"] as? [[String: Any]]).map { ps in
            ps.map {
                let pPath = $0["path"] as? String ?? ""
                let pVmPath = $0["vm_path"] as? String ?? ""
                let pHasFolder: Bool? = ($0["has_folder"] as? Bool) ?? ($0["has_folder"] as? NSNumber).map { $0.intValue != 0 }
                let pDefaultNodes = ($0["default_nodes"] as? [String]) ?? []
                let pStatus = ($0["status"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "active"
                return ProjectItem(
                    slug: $0["slug"] as? String ?? "",
                    title: ($0["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? ($0["slug"] as? String ?? ""),
                    path: pPath,
                    status: pStatus,
                    leadAgentId: ($0["lead_agent_id"] as? NSNumber)?.intValue ?? 0,
                    leadTaskId: ($0["lead_task_id"] as? NSNumber)?.intValue ?? 0,
                    hasFolder: pHasFolder,
                    vmPath: pVmPath,
                    defaultNodes: pDefaultNodes,
                    doneCount: ($0["done_count"] as? NSNumber)?.intValue ?? 0,
                    unreadDoneCount: ($0["unread_done_count"] as? NSNumber)?.intValue ?? 0,
                    subagentOwnerWaitingCount: ($0["subagent_owner_waiting_count"] as? NSNumber)?.intValue ?? 0,
                    lastOutcomeAt: ($0["last_outcome_at"] as? NSNumber)?.int64Value ?? 0,
                    createdAt: ($0["created_at"] as? NSNumber)?.int64Value ?? 0
                )
            }
        }
        var agentMeta: [Int: (kind: String, model: String, effort: String)] = [:]
        let usageMap = (v["agents"] as? [[String: Any]] ?? []).reduce(into: [Int: Int]()) { acc, a in
            guard let aid = (a["id"] as? NSNumber)?.intValue, aid > 0 else { return }
            agentMeta[aid] = (a["kind"] as? String ?? "", a["model"] as? String ?? "", a["effort"] as? String ?? "")
            guard let raw = a["usage"] as? String, let d = raw.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: d) as? [String: [String: Any]] else { return }
            let sum = obj.values.reduce(0) { $0 + (($1["total"] as? NSNumber)?.intValue ?? 0) }
            if sum > 0 { acc[aid] = sum }
        }
        var tasks: [TaskItem]? = nil
        if let ts = v["tasks"] as? [[String: Any]] {
            var next = ts.map { r -> TaskItem in
                func summary(_ key: String) -> String { Self.summary(r[key] as? String ?? "") }
                let ci = (r["context_inject"] as? [String: Any])
                    ?? ((r["context_inject"] as? String).flatMap { $0.data(using: .utf8) }.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] })
                    ?? [:]
                let ciRules = ((ci["rule_ids"] ?? ci["rules"]) as? [Any])?.compactMap { ($0 as? NSNumber)?.intValue }.filter { $0 > 0 } ?? []
                let tid = r["id"] as? Int ?? 0, aid = (r["agent_id"] as? NSNumber)?.intValue ?? 0
                let rawTok = (r["tokens"] as? NSNumber)?.intValue
                    ?? (r["total_tokens"] as? NSNumber)?.intValue
                    ?? ((r["usage"] as? [String: Any])?["total"] as? NSNumber)?.intValue
                    ?? usageMap[aid] ?? 0
                let tok = rawTok > 0 ? rawTok : (prevTok[tid] ?? 0)
                var depIds: [Int] = []
                if let rawDep = r["depends_on_json"] as? String, let dData = rawDep.data(using: .utf8),
                   let arr = try? JSONSerialization.jsonObject(with: dData) as? [Any] {
                    for el in arr { if let n = (el as? NSNumber)?.intValue, n > 0, !depIds.contains(n) { depIds.append(n) } }
                }
                if let d0 = (r["depends_on"] as? NSNumber)?.intValue, d0 > 0, !depIds.contains(d0) { depIds.insert(d0, at: 0) }
                let cl = ClarifyPrompt.parse(r["clarify"])
                return TaskItem(
                    id: tid, title: r["title"] as? String ?? "",
                    status: r["status"] as? String ?? "", project: r["project"] as? String ?? "",
                    need: summary("need"), updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                    sessionTitle: r["session_title"] as? String ?? "",
                    why: summary("why"), quote: summary("quote"), outcome: summary("outcome"),
                    progress: summary("progress"), lastLog: ["tool-item", "command"].contains(r["last_log_who"] as? String ?? "") ? "" : summary("last_log"),
                    lastLogWho: r["last_log_who"] as? String ?? "", mode: r["mode"] as? String ?? "", device: r["device"] as? String ?? "",
                    sourceNode: r["source_node"] as? String ?? "", origin: r["origin"] as? String ?? "",
                    hasView: ((r["has_custom_view"] ?? r["has_view"]) as? NSNumber)?.boolValue ?? false,
                    workspaceDecision: r["workspace_decision"] as? Bool ?? false,
                    question: cl?.question ?? "",
                    viewRev: (r["view_rev"] as? NSNumber)?.int64Value ?? 0,
                    parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                    handoffFrom: r["handoff_from"] as? String ?? "",
                    agentId: aid, agentRole: r["agent_role"] as? String ?? "",
                    agentKind: r["agent_kind"] as? String ?? "", agentName: r["agent_name"] as? String ?? "",
                    provider: (r["provider"] as? String) ?? "",
                    agentModel: (r["agent_model"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.model ?? ""),
                    agentEffort: (r["agent_effort"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? (agentMeta[aid]?.effort ?? ""),
                    toolCalls: (r["tool_calls"] as? NSNumber)?.intValue ?? 0, toolErrors: (r["tool_errors"] as? NSNumber)?.intValue ?? 0, tokens: tok,
                    checksPassed: (r["checks_passed"] as? NSNumber)?.intValue ?? 0, checksFailed: (r["checks_failed"] as? NSNumber)?.intValue ?? 0,
                    diffStat: (r["diff_stat"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                    contextInjectTrigger: ci["trigger"] as? String ?? "", contextInjectNote: ci["note"] as? String ?? "",
                    contextInjectRules: ciRules, contextInjectCount: (ci["count"] as? NSNumber)?.intValue ?? 0,
                    clarifyOptions: cl?.options ?? [], clarifyTaskId: cl?.taskId ?? 0,
                    needsIsError: r["needs_is_error"] as? Bool,
                    hasPendingApproval: (r["has_pending_approval"] as? Bool) ?? ((r["has_pending_approval"] as? NSNumber)?.intValue == 1),
                    isSystemService: (r["is_system_service"] as? Bool) ?? false,
                    isSessionRoot: (r["is_session_root"] as? Bool) ?? (((r["is_session_root"] as? NSNumber)?.intValue ?? 0) != 0),
                    reviewedAt: (r["reviewed_at"] as? NSNumber)?.int64Value ?? 0,
                    checkedAt: (r["checked_at"] as? NSNumber)?.int64Value ?? 0,
                    checkedLogId: (r["checked_log_id"] as? NSNumber)?.intValue ?? 0,
                    unreadUpdates: (r["unread_updates"] as? NSNumber)?.intValue ?? 0,
                    pendingInboxCount: (r["pending_inbox_count"] as? NSNumber)?.intValue ?? 0,
                    pinned: ((r["pinned"] as? NSNumber)?.intValue ?? 0) != 0 || (r["pinned"] as? Bool) == true,
                    outcomeComplete: (r["outcome_complete"] as? Bool) == true,
                    hasOutcomeHtml: ((r["has_outcome_html"] as? NSNumber)?.intValue ?? 0) != 0 || (r["has_outcome_html"] as? Bool) == true,
                    hasOutcomeDiff: ((r["has_outcome_diff"] as? NSNumber)?.intValue ?? 0) != 0 || (r["has_outcome_diff"] as? Bool) == true,
                    dependsOn: depIds,
                    dependsOnTitles: (r["depends_on_titles"] as? [String]) ?? [],
                    followsUpId: (r["follows_up_id"] as? NSNumber)?.intValue ?? 0,
                    threadRootId: (r["thread_root_id"] as? NSNumber)?.intValue ?? 0,
                    estimatedMins: (r["estimated_mins"] as? NSNumber)?.intValue ?? 0,
                    startedAt: (r["started_at"] as? NSNumber)?.int64Value ?? 0,
                    completedAt: (r["completed_at"] as? NSNumber)?.int64Value ?? 0,
                    assignee: (r["assignee"] as? String ?? "agent").lowercased(),
                    dueAt: (r["due_at"] as? NSNumber)?.int64Value ?? 0,
                    activeMins: (r["active_mins"] as? NSNumber)?.doubleValue ?? 0,
                    humanWaitMins: (r["human_wait_mins"] as? NSNumber)?.doubleValue ?? 0,
                    timingPaused: (r["timing_paused"] as? Bool) ?? ((r["timing_paused"] as? NSNumber)?.intValue == 1),
                    clarifyId: cl?.id ?? 0, clarifyFields: cl?.fields ?? [], clarifySubmitLabel: cl?.submitLabel ?? "",
                    sessionIsExternal: (r["session_is_external"] as? Bool) ?? (((r["session_is_external"] as? NSNumber)?.intValue ?? 0) != 0),
                    executionTarget: (r["execution_target"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                    needsKind: (r["needs_kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                    subagentOwnerWaitingCount: (r["subagent_owner_waiting_count"] as? NSNumber)?.intValue ?? 0,
                    subagentWaitingCount: (r["subagent_waiting_count"] as? NSNumber)?.intValue ?? 0,
                    subagentErrorCount: (r["subagent_error_count"] as? NSNumber)?.intValue ?? 0,
                    waitingSubagentIds: (r["waiting_subagent_ids"] as? [Any] ?? []).compactMap { el in
                        if let s = el as? String, !s.isEmpty { return s }
                        if let n = el as? NSNumber { return n.stringValue }
                        return nil
                    },
                    outcomeAt: (r["outcome_at"] as? NSNumber)?.int64Value ?? 0,
                    at: (r["at"] as? NSNumber)?.int64Value ?? 0
                )
            }
            if next.contains(where: { $0.codexThreadID != nil }) {
                let names = Self.codexTitles()
                for i in next.indices { next[i].applyChatName(from: names) }
            }
            tasks = next
        }
        let approvals: [ApprovalItem]? = (v["approvals"] as? [[String: Any]]).map { rows in
            let text = { (r: [String: Any], k: String) -> String in r[k] as? String ?? "" }
            let flag = { (r: [String: Any], k: String) -> Bool in (r[k] as? Bool) ?? ((r[k] as? NSNumber)?.intValue == 1) }
            return rows.map { r in
                let canAlways = (r["can_always_allow"] as? Bool) ?? (r["can_always_allow"] as? NSNumber).map { $0.intValue != 0 }
                return ApprovalItem(id: text(r, "id"), taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0, tool: text(r, "tool"), action: text(r, "action"),
                                    summary: text(r, "summary"), targetApp: text(r, "target_app"), targetUrl: text(r, "target_url"), status: text(r, "status"),
                                    taskTitle: text(r, "task_title"), detail: r["detail"] as? String, previewHtml: text(r, "preview_html"), canAlwaysAllow: canAlways,
                                    directExec: flag(r, "direct_exec"), directExecSilent: flag(r, "direct_exec_silent"))
            }.filter { $0.status == "pending" }
        }
        let approvalPolicies: [ApprovalPolicyItem]? = (v["approval_policies"] as? [[String: Any]]).map { $0.map(ApprovalPolicyItem.init) }
        let autonomyMode = (v["autonomy_mode"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        let objects: [ObjectItem]? = (v["objects"] as? [[String: Any]]).map { $0.map(ObjectItem.init) }
        let apps: [AppItem]? = (v["apps"] as? [[String: Any]]).map { $0.map(AppItem.init) }
        let nodes: [NodeItem]? = (v["nodes"] as? [[String: Any]]).map { ns in
            ns.map { d -> NodeItem in
                let meta = (d["meta"] as? String).flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
                let online = (d["online"] as? Bool) ?? (d["online"] as? NSNumber)?.boolValue
                return NodeItem(id: d["id"] as? String ?? "", name: d["name"] as? String ?? "", kind: d["kind"] as? String ?? "", seen: (d["seen"] as? NSNumber)?.int64Value ?? 0, engine: meta?["engine"] as? String ?? "", online: online)
            }
        }
        let alwaysOnAgents: [AlwaysOnAgent]? = (v["always_on_agents"] as? [[String: Any]]).map { $0.map(AlwaysOnAgent.init).filter { !$0.id.isEmpty } }
        let specialists: [SpecialistItem]? = (v["specialists"] as? [[String: Any]]).map { $0.map(SpecialistItem.init).filter { !$0.title.isEmpty } }
        let planning = (v["planning"] as? Bool) ?? false
        let planningFolders = Set((v["planning_folders"] as? [String]) ?? [])
        let now = (v["now"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000)
        return ParsedDashboardState(
            rules: rules,
            projects: projects,
            tasks: tasks,
            approvals: approvals,
            approvalPolicies: approvalPolicies,
            autonomyMode: autonomyMode,
            objects: objects,
            apps: apps,
            nodes: nodes,
            alwaysOnAgents: alwaysOnAgents,
            specialists: specialists,
            planning: planning,
            planningFolders: planningFolders,
            now: now
        )
    }
}
