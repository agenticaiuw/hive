// AUTO-GENERATED FILE — DO NOT EDIT DIRECTLY.
// Source of truth: `contracts/schemas/` (Rust crate `hive-contracts`).
// Regenerate: `cargo run -p hive-contracts --bin gen-ts`
// Verify parity: `cargo run -p hive-contracts --bin gen-ts -- --check`

/** Owner approval card wire payload. */
export interface ApprovalCardDto {
  id: string; task_id?: number; task_title?: string; agent_name?: string; project?: string;
  folder?: string; tool?: string; action?: string; summary?: string; purpose?: string;
  detail?: string; target_url?: string; target_app?: string; preview_html?: string;
  direct_exec?: boolean; direct_exec_silent?: boolean; status?: string; at?: number;
}

/** Per-action approval policy row inside autonomy settings and inspector. */
export interface ApprovalPolicyDto {
  tool: string; action: string; allow?: boolean; allowed?: boolean; label?: string; detail?: string;
  effect_class?: string; configurable?: boolean; allow_id?: number;
}

/** Boolean or SQLite 0/1 integer flag. */
export type BoolOrInt = boolean | number;

/** Plain string or structured clarify option. */
export type ClarifyChoiceDto = string | ClarifyOptionDto;

/** Structured option inside a clarification prompt. */
export interface ClarifyOptionDto {
  label: string; value?: string; recommended?: boolean; detail?: string;
}

/** Persisted composer draft with rich HTML and inline quote payloads. */
export interface ComposerDraftDto {
  html: string; quotes: InlineQuoteDto[]; target?: ComposerTargetDto;
}

/** Target scope for a unified composer submission or draft. */
export type ComposerTargetDto =
  | { kind: 'home' }
  | { kind: 'project'; slug: string; folder?: string }
  | { kind: 'task'; taskId: number; title?: string; project?: string }
  | { kind: 'decision'; taskId: number; question: string; project?: string }
  | { kind: 'subagent'; subagentId: string; name: string; project?: string };

/** Counterfactual dry-run evaluation output for a candidate rule. */
export interface DryRunResultDto {
  ok?: boolean; id?: number; ran_at?: number; mode?: string; repo_path?: string;
  commits_scanned?: number; files_scanned?: number; path_glob_matches?: number;
  commit_hits?: unknown[]; file_hits?: unknown[]; matches?: unknown[];
  false_positive_count?: number; check_cmd_ran?: boolean; check_cmd_passed?: boolean | null;
  check_cmd_output?: string; clean?: boolean; summary?: string; error?: string;
}

/** Dev-Mode Glass-Box Inspector payload (`GET /api/tasks/:id/inspector`). */
export interface GlassBoxInspectorPayloadDto {
  ok?: boolean; task_id: number; context_brief?: InspectorContextBriefDto;
  token_usage?: InspectorTokenUsageDto; guards: InspectorGuardDto[]; routing: InspectorRoutingDto;
  autonomy: InspectorAutonomyDto;
}

/** Either a string or numeric identifier. */
export type IdValue = string | number;

/** Inline quote chip payload embedded in composer drafts and prompts. */
export interface InlineQuoteDto {
  id: string; kind: InlineQuoteKindDto; label: string; text?: string; src?: string; taskId?: number;
  path?: string; line?: number; selector?: string; fileSize?: number; localPathRef?: boolean;
}

/** Inline quote chip kind inside the unified composer. */
export type InlineQuoteKindDto = 'image' | 'task' | 'decision' | 'text' | 'file-line' | 'element' | 'local-file';

/** Autonomy mode and approval policy list inside the inspector. */
export interface InspectorAutonomyDto {
  autonomy_mode: string; approval_policies: ApprovalPolicyDto[];
}

/** Compiled context brief summary for a task. */
export interface InspectorContextBriefDto {
  text?: string; brief?: string; token_estimate?: number; rules_count?: number;
  memories_count?: number;
}

/** Model routing fallback or failover log item. */
export interface InspectorFallbackDto {
  at?: number; message: string;
}

/** Gate, check, or approval event shown in the Glass-Box Inspector. */
export interface InspectorGuardDto {
  id: IdValue; kind: string; status: string; label: string; detail?: string; at?: number;
}

/** Per-provider quota map inside routing diagnostics. */
export interface InspectorQuotasDto {
  providers?: Record<string, ProviderQuotaSummaryDto>;
}

/** Active model routing and failover diagnostics. */
export interface InspectorRoutingDto {
  provider: string; model: string; effort?: string; reason?: string;
  fallbacks?: InspectorFallbackDto[]; quotas?: InspectorQuotasDto;
}

/** Token accounting breakdown for a task. */
export interface InspectorTokenUsageDto {
  total: number; input: number; output: number; cached: number; active_thread?: number;
  brief_tokens?: number;
}

/** Queued or executed Apple MDM command record. */
export interface MdmCommandDto {
  id: number; uuid: string; udid: string; command_type: string; status: string; updated: number;
}

/** Hive Autopilot / Apple MDM server configuration. */
export interface MdmConfigDto {
  enabled: boolean; server_host: string; team_id: string; santa_enabled: boolean;
  santa_auto_allow_generated: boolean; ios_supervision_enabled: boolean; browser_forcelist: boolean;
  apple_events_count?: number; protected_paths?: string[];
}

/** Signed CRX3 browser extension package metadata. */
export interface MdmCrxInfoDto {
  ext_id: string; version?: string; size?: number;
}

/** Enrolled Apple MDM device record. */
export interface MdmDeviceDto {
  udid: string; name: string; platform: string; os_version: string; enrolled: number;
  last_seen: number;
}

/** Live Autopilot / Apple MDM status payload. */
export interface MdmStatusDto {
  enabled?: boolean; config?: MdmConfigDto; crx?: MdmCrxInfoDto | null; rootd_installed?: boolean;
  devices?: MdmDeviceDto[]; commands?: MdmCommandDto[]; santa_rules?: SantaRuleDto[];
  santa_events?: SantaEventDto[]; supervision_guide?: unknown;
}

/** Canonical Hive project wire payload. */
export interface ProjectDto {
  slug: string; name?: string; title?: string; path?: string; vm_path?: string;
  has_folder?: boolean; status?: string; default_nodes?: StringOrList; branch?: string;
  lead_agent_id?: number; lead_task_id?: number; done_count?: number; unread_done_count?: number;
  waiting_count?: number; subagent_owner_waiting_count?: number; last_outcome_at?: number;
  created_at?: number;
}

/** Provider quota usage summary inside the inspector. */
export interface ProviderQuotaSummaryDto {
  used?: number; limit?: number; status?: string; label?: string;
}

/** Active or persisted Hive rule wire payload. */
export interface RuleDto {
  id: number; text: string; scope?: string; quote?: string; check_cmd?: string; path_glob?: string;
  enforcement_mode?: string; status?: string; active?: BoolOrInt; hits?: number; overrides?: number;
  exposures?: number; acks?: number; utility?: number; noisy?: boolean; rationale?: string;
  origin_task_id?: number; at?: number;
}

/** Non-blocking staged rule proposal awaiting confirmation. */
export interface RuleProposalDto {
  id: number; text: string; scope?: string; quote?: string; rationale?: string;
  failure_mode?: string; tradeoff?: string; check_cmd?: string; path_glob?: string;
  enforcement_mode?: string; status?: string; at?: number; updated?: number;
  origin_task_id?: number; origin?: RuleProposalOriginDto; dry_run?: DryRunResultDto;
}

/** Origin context describing why a rule proposal was staged. */
export interface RuleProposalOriginDto {
  task_id?: number; source?: string; context?: string;
}

/** Recent Santa telemetry event entry. */
export interface SantaEventDto {
  machine_id: string; kind: string; detail?: string; at: number;
}

/** North Pole Santa allow/block or CEL rule entry. */
export interface SantaRuleDto {
  identifier: string; rule_type: string; policy: string; cel_expr?: string; custom_msg?: string;
  expires_at?: number;
}

/** Live settings catalog item or hydrated inline task setting control. */
export interface SettingControlDto {
  key: string; title: string; label?: string; summary?: string; detail?: string; hint?: string;
  consequence?: string; section?: string; kind?: string; default?: unknown; current?: unknown;
  current_text?: string; target_value?: unknown; undo_value?: unknown; active?: boolean;
  button_label?: string; options?: SettingOptionDto[]; meta?: Record<string, unknown>;
  extra_json?: string; extra?: unknown;
}

/** Select choice inside a setting catalog entry. */
export interface SettingOptionDto {
  value: string; label: string; detail?: string;
}

/** Either a single string or a list of strings. */
export type StringOrList = string | string[];

/** Active or recent child subagent payload. */
export interface SubagentDto {
  id: string; task_id?: number; parent_task_id?: number; name: string; title?: string;
  status: string; model?: string; effort?: string; activity?: string; summary?: string;
  prompt?: string; why?: string; need?: string; needs_kind?: string; needs_is_error?: boolean;
  human_required?: boolean; has_pending_approval?: boolean; updated?: number; at?: number;
}

/** Structured clarification or follow-up prompt attached to a task. */
export interface TaskClarifyDto {
  id?: IdValue; question?: string; why?: string; options?: ClarifyChoiceDto[];
  fields?: Array<Record<string, unknown>>; non_blocking?: boolean;
}

/** Canonical Hive task wire payload. */
export interface TaskDto {
  id: number; title: string; session_title?: string; project?: string; status: TaskStatus;
  quote?: string; outcome?: string; outcome_html?: string; outcome_diff?: string; progress?: string;
  why?: string; need?: string; needs_kind?: string; needs_is_error?: boolean;
  human_required?: boolean; has_pending_approval?: boolean; assignee?: string; mode?: string;
  agent_id?: number; agent_name?: string; agent_role?: string; parent_task_id?: number;
  request_id?: number; device?: string; nodes?: StringOrList; execution_target?: string;
  at?: number; started_at?: number; completed_at?: number; updated?: number; outcome_at?: number;
  reviewed_at?: number; active_ms?: number; is_subagent?: boolean; is_session_root?: boolean;
  is_system_service?: boolean; subagent_owner_waiting_count?: number; pinned?: boolean;
  clarify?: TaskClarifyDto | null; follow_up?: TaskClarifyDto | null;
}

/** Canonical lifecycle status of a Hive task. */
export type TaskStatus = 'open' | 'working' | 'needs' | 'idle' | 'queued' | 'waiting_on' | 'done' | 'dropped';

/** Prompt-centric timeline event entry. */
export interface TimelineEventDto {
  id: string; at: number; text: string; who?: string; sender_name?: string; sender_project?: string;
  sender_task_id?: number; followup_task_id?: number; followup_task_title?: string;
  client_msg_id?: string; attachments?: unknown[]; tasks?: TimelinePromptTaskDto[];
  trace_summary?: TraceSummaryDto;
}

/** Derived task summary attached to a timeline prompt. */
export interface TimelinePromptTaskDto {
  id: number; title: string; status: TaskStatus; updated?: number; at?: number; started_at?: number;
  completed_at?: number; reviewed_at?: number; unread?: boolean; active_subagent_id?: string;
  active_subagent_name?: string;
}

/** Lightweight trace counters attached to a timeline prompt. */
export interface TraceSummaryDto {
  steps?: number; subagents?: number; active_subagents?: number; thinking?: number;
  thinking_duration_ms?: number; has_trace?: boolean;
}
