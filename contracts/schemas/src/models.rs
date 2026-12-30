//! Core workspace domain DTOs: tasks, projects, subagents, timeline events, and approvals.

use crate::dto_struct;
use crate::ts_emit::TsDecl;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Canonical lifecycle status of a Hive task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open, Working, Needs, Idle, Queued, WaitingOn, Done, Dropped,
}

impl TaskStatus {
    pub const ALL: &'static [Self] = &[
        Self::Open, Self::Working, Self::Needs, Self::Idle,
        Self::Queued, Self::WaitingOn, Self::Done, Self::Dropped,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Working => "working",
            Self::Needs => "needs",
            Self::Idle => "idle",
            Self::Queued => "queued",
            Self::WaitingOn => "waiting_on",
            Self::Done => "done",
            Self::Dropped => "dropped",
        }
    }
}

/// Wire union representing either a single string or a list of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StringOrList { Single(String), List(Vec<String>) }

/// Wire union representing either a string or numeric identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IdValue { Str(String), Num(i64) }

dto_struct! {
    pub struct ClarifyOptionDto("Structured option inside a clarification prompt.") {
        label: String => "string",
        value?: String => "string",
        recommended?: bool => "boolean",
        detail?: String => "string",
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ClarifyChoiceDto { Text(String), Option(ClarifyOptionDto) }

dto_struct! {
    pub struct TaskClarifyDto("Structured clarification or follow-up prompt attached to a task.") {
        id?: IdValue => "IdValue",
        question?: String => "string",
        why?: String => "string",
        options?: Vec<ClarifyChoiceDto> => "ClarifyChoiceDto[]",
        fields?: Vec<Map<String, Value>> => "Array<Record<string, unknown>>",
        non_blocking?: bool => "boolean",
    }
}

dto_struct! {
    pub struct TaskDto("Canonical Hive task wire payload.") {
        id: i64 => "number",
        title: String => "string",
        session_title?: String => "string",
        project?: String => "string",
        status: TaskStatus => "TaskStatus",
        quote?: String => "string",
        outcome?: String => "string",
        outcome_html?: String => "string",
        outcome_diff?: String => "string",
        progress?: String => "string",
        why?: String => "string",
        need?: String => "string",
        needs_kind?: String => "string",
        needs_is_error?: bool => "boolean",
        human_required?: bool => "boolean",
        has_pending_approval?: bool => "boolean",
        assignee?: String => "string",
        mode?: String => "string",
        agent_id?: i64 => "number",
        agent_name?: String => "string",
        agent_role?: String => "string",
        parent_task_id?: i64 => "number",
        request_id?: i64 => "number",
        device?: String => "string",
        nodes?: StringOrList => "StringOrList",
        execution_target?: String => "string",
        at?: i64 => "number",
        started_at?: i64 => "number",
        completed_at?: i64 => "number",
        updated?: i64 => "number",
        outcome_at?: i64 => "number",
        reviewed_at?: i64 => "number",
        active_ms?: i64 => "number",
        is_subagent?: bool => "boolean",
        is_session_root?: bool => "boolean",
        is_system_service?: bool => "boolean",
        subagent_owner_waiting_count?: i64 => "number",
        pinned?: bool => "boolean",
        clarify?: TaskClarifyDto => "TaskClarifyDto | null",
        follow_up?: TaskClarifyDto => "TaskClarifyDto | null",
    }
}

dto_struct! {
    pub struct ProjectDto("Canonical Hive project wire payload.") {
        slug: String => "string",
        name?: String => "string",
        title?: String => "string",
        path?: String => "string",
        vm_path?: String => "string",
        has_folder?: bool => "boolean",
        status?: String => "string",
        default_nodes?: StringOrList => "StringOrList",
        branch?: String => "string",
        lead_agent_id?: i64 => "number",
        lead_task_id?: i64 => "number",
        done_count?: i64 => "number",
        unread_done_count?: i64 => "number",
        waiting_count?: i64 => "number",
        subagent_owner_waiting_count?: i64 => "number",
        last_outcome_at?: i64 => "number",
        created_at?: i64 => "number",
    }
}

dto_struct! {
    pub struct SubagentDto("Active or recent child subagent payload.") {
        id: String => "string",
        task_id?: i64 => "number",
        parent_task_id?: i64 => "number",
        name: String => "string",
        title?: String => "string",
        status: String => "string",
        model?: String => "string",
        effort?: String => "string",
        activity?: String => "string",
        summary?: String => "string",
        prompt?: String => "string",
        why?: String => "string",
        need?: String => "string",
        needs_kind?: String => "string",
        needs_is_error?: bool => "boolean",
        human_required?: bool => "boolean",
        has_pending_approval?: bool => "boolean",
        updated?: i64 => "number",
        at?: i64 => "number",
    }
}

dto_struct! {
    pub struct TimelinePromptTaskDto("Derived task summary attached to a timeline prompt.") {
        id: i64 => "number",
        title: String => "string",
        status: TaskStatus => "TaskStatus",
        updated?: i64 => "number",
        at?: i64 => "number",
        started_at?: i64 => "number",
        completed_at?: i64 => "number",
        reviewed_at?: i64 => "number",
        unread?: bool => "boolean",
        active_subagent_id?: String => "string",
        active_subagent_name?: String => "string",
    }
}

dto_struct! {
    pub struct TraceSummaryDto("Lightweight trace counters attached to a timeline prompt.") {
        steps?: u64 => "number",
        subagents?: u64 => "number",
        active_subagents?: u64 => "number",
        thinking?: u64 => "number",
        thinking_duration_ms?: i64 => "number",
        has_trace?: bool => "boolean",
    }
}

dto_struct! {
    pub struct TimelineEventDto("Prompt-centric timeline event entry.") {
        id: String => "string",
        at: i64 => "number",
        text: String => "string",
        who?: String => "string",
        sender_name?: String => "string",
        sender_project?: String => "string",
        sender_task_id?: i64 => "number",
        followup_task_id?: i64 => "number",
        followup_task_title?: String => "string",
        client_msg_id?: String => "string",
        attachments?: Vec<Value> => "unknown[]",
        tasks?: Vec<TimelinePromptTaskDto> => "TimelinePromptTaskDto[]",
        trace_summary?: TraceSummaryDto => "TraceSummaryDto",
    }
}

dto_struct! {
    pub struct ApprovalCardDto("Owner approval card wire payload.") {
        id: String => "string",
        task_id?: i64 => "number",
        task_title?: String => "string",
        agent_name?: String => "string",
        project?: String => "string",
        folder?: String => "string",
        tool?: String => "string",
        action?: String => "string",
        summary?: String => "string",
        purpose?: String => "string",
        detail?: String => "string",
        target_url?: String => "string",
        target_app?: String => "string",
        preview_html?: String => "string",
        direct_exec?: bool => "boolean",
        direct_exec_silent?: bool => "boolean",
        status?: String => "string",
        at?: i64 => "number",
    }
}

pub fn ts_decls() -> Vec<TsDecl> {
    vec![
        TsDecl::StringUnion {
            name: "TaskStatus",
            doc: "Canonical lifecycle status of a Hive task.",
            variants: &["open", "working", "needs", "idle", "queued", "waiting_on", "done", "dropped"],
        },
        TsDecl::Alias { name: "StringOrList", doc: "Either a single string or a list of strings.", ty: "string | string[]" },
        TsDecl::Alias { name: "IdValue", doc: "Either a string or numeric identifier.", ty: "string | number" },
        TsDecl::Alias { name: "ClarifyChoiceDto", doc: "Plain string or structured clarify option.", ty: "string | ClarifyOptionDto" },
        ClarifyOptionDto::ts_decl(), TaskClarifyDto::ts_decl(), TaskDto::ts_decl(),
        ProjectDto::ts_decl(), SubagentDto::ts_decl(), TimelinePromptTaskDto::ts_decl(),
        TraceSummaryDto::ts_decl(), TimelineEventDto::ts_decl(), ApprovalCardDto::ts_decl(),
    ]
}
