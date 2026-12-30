//! Rules, non-blocking rule proposals, counterfactual dry-run results, and Glass-Box Inspector DTOs.

use crate::dto_struct;
use crate::models::IdValue;
use crate::ts_emit::TsDecl;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// SQLite-compatible boolean flag that may arrive as `boolean` or `0`/`1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BoolOrInt {
    Bool(bool),
    Int(i64),
}

dto_struct! {
    pub struct RuleDto("Active or persisted Hive rule wire payload.") {
        id: i64 => "number",
        text: String => "string",
        scope?: String => "string",
        quote?: String => "string",
        check_cmd?: String => "string",
        path_glob?: String => "string",
        enforcement_mode?: String => "string",
        status?: String => "string",
        active?: BoolOrInt => "BoolOrInt",
        hits?: i64 => "number",
        overrides?: i64 => "number",
        exposures?: i64 => "number",
        acks?: i64 => "number",
        utility?: f64 => "number",
        noisy?: bool => "boolean",
        rationale?: String => "string",
        origin_task_id?: i64 => "number",
        at?: i64 => "number",
    }
}

dto_struct! {
    pub struct DryRunResultDto("Counterfactual dry-run evaluation output for a candidate rule.") {
        ok?: bool => "boolean",
        id?: i64 => "number",
        ran_at?: i64 => "number",
        mode?: String => "string",
        repo_path?: String => "string",
        commits_scanned?: u64 => "number",
        files_scanned?: u64 => "number",
        path_glob_matches?: u64 => "number",
        commit_hits?: Vec<Value> => "unknown[]",
        file_hits?: Vec<Value> => "unknown[]",
        matches?: Vec<Value> => "unknown[]",
        false_positive_count?: u64 => "number",
        check_cmd_ran?: bool => "boolean",
        check_cmd_passed?: bool => "boolean | null",
        check_cmd_output?: String => "string",
        clean?: bool => "boolean",
        summary?: String => "string",
        error?: String => "string",
    }
}

dto_struct! {
    pub struct RuleProposalOriginDto("Origin context describing why a rule proposal was staged.") {
        task_id?: i64 => "number",
        source?: String => "string",
        context?: String => "string",
    }
}

dto_struct! {
    pub struct RuleProposalDto("Non-blocking staged rule proposal awaiting confirmation.") {
        id: i64 => "number",
        text: String => "string",
        scope?: String => "string",
        quote?: String => "string",
        rationale?: String => "string",
        failure_mode?: String => "string",
        tradeoff?: String => "string",
        check_cmd?: String => "string",
        path_glob?: String => "string",
        enforcement_mode?: String => "string",
        status?: String => "string",
        at?: i64 => "number",
        updated?: i64 => "number",
        origin_task_id?: i64 => "number",
        origin?: RuleProposalOriginDto => "RuleProposalOriginDto",
        dry_run?: DryRunResultDto => "DryRunResultDto",
    }
}

dto_struct! {
    pub struct InspectorGuardDto("Gate, check, or approval event shown in the Glass-Box Inspector.") {
        id: IdValue => "IdValue",
        kind: String => "string",
        status: String => "string",
        label: String => "string",
        detail?: String => "string",
        at?: i64 => "number",
    }
}

dto_struct! {
    pub struct InspectorContextBriefDto("Compiled context brief summary for a task.") {
        text?: String => "string",
        brief?: String => "string",
        token_estimate?: u64 => "number",
        rules_count?: u64 => "number",
        memories_count?: u64 => "number",
    }
}

dto_struct! {
    pub struct InspectorTokenUsageDto("Token accounting breakdown for a task.") {
        total: u64 => "number",
        input: u64 => "number",
        output: u64 => "number",
        cached: u64 => "number",
        active_thread?: u64 => "number",
        brief_tokens?: u64 => "number",
    }
}

dto_struct! {
    pub struct InspectorFallbackDto("Model routing fallback or failover log item.") {
        at?: i64 => "number",
        message: String => "string",
    }
}

dto_struct! {
    pub struct ProviderQuotaSummaryDto("Provider quota usage summary inside the inspector.") {
        used?: f64 => "number",
        limit?: f64 => "number",
        status?: String => "string",
        label?: String => "string",
    }
}

dto_struct! {
    pub struct InspectorQuotasDto("Per-provider quota map inside routing diagnostics.") {
        providers?: BTreeMap<String, ProviderQuotaSummaryDto> => "Record<string, ProviderQuotaSummaryDto>",
    }
}

dto_struct! {
    pub struct InspectorRoutingDto("Active model routing and failover diagnostics.") {
        provider: String => "string",
        model: String => "string",
        effort?: String => "string",
        reason?: String => "string",
        fallbacks?: Vec<InspectorFallbackDto> => "InspectorFallbackDto[]",
        quotas?: InspectorQuotasDto => "InspectorQuotasDto",
    }
}

dto_struct! {
    pub struct ApprovalPolicyDto("Per-action approval policy row inside autonomy settings and inspector.") {
        tool: String => "string",
        action: String => "string",
        allow?: bool => "boolean",
        allowed?: bool => "boolean",
        label?: String => "string",
        detail?: String => "string",
        effect_class?: String => "string",
        configurable?: bool => "boolean",
        allow_id?: i64 => "number",
    }
}

dto_struct! {
    pub struct InspectorAutonomyDto("Autonomy mode and approval policy list inside the inspector.") {
        autonomy_mode: String => "string",
        approval_policies: Vec<ApprovalPolicyDto> => "ApprovalPolicyDto[]",
    }
}

dto_struct! {
    pub struct GlassBoxInspectorPayloadDto("Dev-Mode Glass-Box Inspector payload (`GET /api/tasks/:id/inspector`).") {
        ok?: bool => "boolean",
        task_id: i64 => "number",
        context_brief?: InspectorContextBriefDto => "InspectorContextBriefDto",
        token_usage?: InspectorTokenUsageDto => "InspectorTokenUsageDto",
        guards: Vec<InspectorGuardDto> => "InspectorGuardDto[]",
        routing: InspectorRoutingDto => "InspectorRoutingDto",
        autonomy: InspectorAutonomyDto => "InspectorAutonomyDto",
    }
}

pub fn ts_decls() -> Vec<TsDecl> {
    vec![
        TsDecl::Alias { name: "BoolOrInt", doc: "Boolean or SQLite 0/1 integer flag.", ty: "boolean | number" },
        RuleDto::ts_decl(),
        DryRunResultDto::ts_decl(),
        RuleProposalOriginDto::ts_decl(),
        RuleProposalDto::ts_decl(),
        InspectorGuardDto::ts_decl(),
        InspectorContextBriefDto::ts_decl(),
        InspectorTokenUsageDto::ts_decl(),
        InspectorFallbackDto::ts_decl(),
        ProviderQuotaSummaryDto::ts_decl(),
        InspectorQuotasDto::ts_decl(),
        InspectorRoutingDto::ts_decl(),
        ApprovalPolicyDto::ts_decl(),
        InspectorAutonomyDto::ts_decl(),
        GlassBoxInspectorPayloadDto::ts_decl(),
    ]
}
