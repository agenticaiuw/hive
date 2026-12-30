import Foundation

struct ParsedDashboardState {
    let projects: [ProjectItem]?
    let tasks: [TaskItem]?
    let approvals: [ApprovalItem]?
    let nodes: [NodeItem]?
    let now: Int64
}

extension IdeStore {
    nonisolated static func parseDashboardState(data: Data) -> ParsedDashboardState? {
        guard let v = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return nil }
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
                    serverWaitingCount: ($0["waiting_count"] as? NSNumber)?.intValue ?? ($0["owner_waiting_count"] as? NSNumber)?.intValue,
                    lastOutcomeAt: ($0["last_outcome_at"] as? NSNumber)?.int64Value ?? 0,
                    createdAt: ($0["created_at"] as? NSNumber)?.int64Value ?? 0
                )
            }
        }
        let tasks: [TaskItem]? = (v["tasks"] as? [[String: Any]]).map { ts in
            ts.map { r -> TaskItem in
                func summary(_ key: String) -> String { Self.summary(r[key] as? String ?? "") }
                let clarify = r["clarify"] as? [String: Any]
                let question = (clarify?["question"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                return TaskItem(
                    id: (r["id"] as? NSNumber)?.intValue ?? 0,
                    title: r["title"] as? String ?? "",
                    status: r["status"] as? String ?? "",
                    project: r["project"] as? String ?? "",
                    need: summary("need"),
                    updated: ((r["updated"] ?? r["at"]) as? NSNumber)?.int64Value ?? 0,
                    sessionTitle: r["session_title"] as? String ?? "",
                    why: summary("why"),
                    outcome: summary("outcome"),
                    progress: summary("progress"),
                    mode: r["mode"] as? String ?? "",
                    device: r["device"] as? String ?? "",
                    hasView: ((r["has_custom_view"] ?? r["has_view"]) as? NSNumber)?.boolValue ?? false,
                    question: question,
                    viewRev: (r["view_rev"] as? NSNumber)?.int64Value ?? 0,
                    parentTaskId: (r["parent_task_id"] as? NSNumber)?.intValue ?? 0,
                    handoffFrom: r["handoff_from"] as? String ?? "",
                    agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0,
                    agentRole: r["agent_role"] as? String ?? "",
                    agentKind: r["agent_kind"] as? String ?? "",
                    agentName: r["agent_name"] as? String ?? "",
                    provider: r["provider"] as? String ?? "",
                    needsIsError: r["needs_is_error"] as? Bool,
                    hasPendingApproval: (r["has_pending_approval"] as? Bool) ?? ((r["has_pending_approval"] as? NSNumber)?.intValue == 1),
                    isSystemService: (r["is_system_service"] as? Bool) ?? false,
                    assignee: (r["assignee"] as? String ?? "agent").lowercased(),
                    sessionIsExternal: (r["session_is_external"] as? Bool) ?? (((r["session_is_external"] as? NSNumber)?.intValue ?? 0) != 0),
                    executionTarget: (r["execution_target"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                    needsKind: (r["needs_kind"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
                    subagentOwnerWaitingCount: (r["subagent_owner_waiting_count"] as? NSNumber)?.intValue ?? 0,
                    waitingSubagentIds: (r["waiting_subagent_ids"] as? [Any] ?? []).compactMap { el in
                        if let s = el as? String, !s.isEmpty { return s }
                        if let n = el as? NSNumber { return n.stringValue }
                        return nil
                    },
                    outcomeAt: (r["outcome_at"] as? NSNumber)?.int64Value ?? 0,
                    at: (r["at"] as? NSNumber)?.int64Value ?? 0
                )
            }
        }
        let approvals: [ApprovalItem]? = (v["approvals"] as? [[String: Any]]).map { rows in
            let text = { (r: [String: Any], k: String) -> String in r[k] as? String ?? "" }
            let flag = { (r: [String: Any], k: String) -> Bool in (r[k] as? Bool) ?? ((r[k] as? NSNumber)?.intValue == 1) }
            return rows.map { r in
                let canAlways = (r["can_always_allow"] as? Bool) ?? (r["can_always_allow"] as? NSNumber).map { $0.intValue != 0 }
                return ApprovalItem(
                    id: text(r, "id"), taskId: (r["task_id"] as? NSNumber)?.intValue ?? 0, agentId: (r["agent_id"] as? NSNumber)?.intValue ?? 0,
                    tool: text(r, "tool"), action: text(r, "action"), summary: text(r, "summary"),
                    targetApp: text(r, "target_app"), targetUrl: text(r, "target_url"), status: text(r, "status"),
                    taskTitle: text(r, "task_title"), detail: r["detail"] as? String, previewHtml: text(r, "preview_html"),
                    canAlwaysAllow: canAlways, directExec: flag(r, "direct_exec"), directExecSilent: flag(r, "direct_exec_silent"),
                    project: text(r, "project"), folder: text(r, "folder"), agentName: text(r, "agent_name"), purpose: text(r, "purpose")
                )
            }.filter { $0.status == "pending" }
        }
        let nodes: [NodeItem]? = (v["nodes"] as? [[String: Any]]).map { ns in
            ns.map { d -> NodeItem in
                let online: Bool? = (d["online"] as? Bool) ?? (d["online"] as? NSNumber).map { $0.intValue != 0 }
                return NodeItem(id: d["id"] as? String ?? "", name: d["name"] as? String ?? "", kind: d["kind"] as? String ?? "", seen: (d["seen"] as? NSNumber)?.int64Value ?? 0, engine: d["engine"] as? String ?? "", online: online)
            }
        }
        let now = (v["now"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970 * 1000)
        return ParsedDashboardState(projects: projects, tasks: tasks, approvals: approvals, nodes: nodes, now: now)
    }
}
