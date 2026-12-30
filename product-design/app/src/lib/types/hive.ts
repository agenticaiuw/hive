export type MainRoute = 'home' | 'project' | 'addons' | 'settings';
export type ProjectTab = 'prompts' | 'not_started' | 'in_progress' | 'done';
export type SettingsTab = 'general' | 'proposals' | 'rules';
export type RightPanelTabKind = 'empty' | 'files' | 'file' | 'terminal' | 'browser' | 'subagents' | 'inspector';

export interface HiveProject { slug: string; name?: string; title?: string; path?: string; vm_path?: string; has_folder?: boolean; status?: string; lead_agent_id?: number; lead_task_id?: number; last_outcome_at?: number; created_at?: number; }
export interface HiveTask { id: number; title: string; session_title?: string; project?: string; status: string; quote?: string; outcome?: string; outcome_html?: string; outcome_diff?: string; progress?: string; why?: string; need?: string; needs_kind?: string; needs_is_error?: boolean; has_pending_approval?: boolean; assignee?: string; mode?: string; agent_id?: number; agent_name?: string; agent_role?: string; parent_task_id?: number; request_id?: number; at?: number; started_at?: number; completed_at?: number; updated?: number; reviewed_at?: number; active_ms?: number; is_subagent?: boolean; is_system_service?: boolean; pinned?: boolean; }
export interface HiveSubagent { id: string; task_id?: number; parent_task_id?: number; name: string; title?: string; status: string; model?: string; effort?: string; activity?: string; summary?: string; prompt?: string; why?: string; need?: string; needs_kind?: string; needs_is_error?: boolean; human_required?: boolean; has_pending_approval?: boolean; updated?: number; at?: number; }
export interface HiveApproval { id: string; task_id?: number; project?: string; tool?: string; action?: string; summary?: string; status?: string; at?: number; }
export interface HiveState { projects: HiveProject[]; tasks: HiveTask[]; subagents: HiveSubagent[]; approvals: HiveApproval[]; dev_mode?: boolean; }
export interface TaskInfluence { kind: 'rule' | 'memory'; id: number; title: string; scope?: string; namespace?: string; tier?: string; default_action: string; changed_to: string; quote?: string; active?: boolean; created_at?: number; }
export interface NormalizedStep { id: string; at: number; kind: 'read' | 'edit' | 'command' | 'search' | 'browser' | 'subagent' | 'gate' | 'other'; verb: string; label: string; target: string; path: string; status: 'running' | 'ok' | 'error'; added: number; removed: number; diff?: string; duration_ms?: number; output?: string; subagent_id?: string; subagent_name?: string; }
export interface ClarifyOption { label: string; value?: string; recommended?: boolean; detail?: string; }
export interface TaskClarify { id?: string | number; question?: string; why?: string; options?: Array<string | ClarifyOption>; non_blocking?: boolean; }
export interface OutcomeRevision { id: number; rev: number; at: number; status: string; outcome: string; outcome_html?: string; outcome_diff?: string; is_current?: boolean; }
export interface TaskOutcome { id: number; title: string; project?: string; status: string; outcome: string; outcome_html?: string; outcome_diff?: string; why?: string; need?: string; at?: number; started_at?: number; completed_at?: number; updated?: number; reviewed_at?: number; active_ms?: number; influences?: TaskInfluence[]; recalled?: TaskInfluence[]; normalized_steps?: Array<Record<string, unknown>>; steps?: Array<Record<string, unknown>>; clarify?: TaskClarify | null; follow_up?: TaskClarify | null; outcome_rev_count?: number; outcome_history?: OutcomeRevision[]; active_subagent?: HiveSubagent | null; }
export interface DevInspectorGuard { id: string | number; kind: string; status: string; label: string; detail?: string; at?: number; }
export interface DevInspectorData {
  ok?: boolean; task_id: number;
  context_brief?: { text?: string; brief?: string; token_estimate?: number; rules_count?: number; memories_count?: number; [key: string]: unknown };
  token_usage?: { total: number; input: number; output: number; cached: number; active_thread?: number; brief_tokens?: number };
  guards: DevInspectorGuard[];
  routing: { provider: string; model: string; effort?: string; reason?: string; fallbacks?: Array<{ at?: number; message: string }>; quotas?: { providers?: Record<string, { used?: number; limit?: number; status?: string; label?: string }> } };
  autonomy: { autonomy_mode: string; approval_policies: Array<{ tool: string; action: string; allow: boolean }> };
}
export interface TimelinePromptTask { id: number; title: string; status: string; updated?: number; at?: number; started_at?: number; completed_at?: number; reviewed_at?: number; unread?: boolean; active_subagent_id?: string; active_subagent_name?: string; }
export interface TimelinePrompt { id: string; at: number; text: string; who?: string; sender_name?: string; sender_project?: string; sender_task_id?: number; tasks?: TimelinePromptTask[]; trace_summary?: { steps?: number; subagents?: number; thinking?: number; has_trace?: boolean }; _optimistic?: boolean; }
export interface ProjectFileEntry { path: string; abs_path?: string; name: string; ext?: string; size?: number; modified?: number; git_status?: string; added?: number; removed?: number; untracked?: boolean; }
export interface ProjectFilesResponse { ok?: boolean; slug: string; base_dir?: string; is_git?: boolean; branch?: string; changed_count?: number; files: ProjectFileEntry[]; }
export interface FilePreviewResponse { ok?: boolean; path: string; resolved_path?: string; name: string; ext?: string; kind: 'markdown' | 'code' | 'text' | 'pdf' | 'html' | 'image' | 'video' | 'audio' | 'binary'; language?: string; content: string | null; diff?: string; added?: number; removed?: number; truncated?: boolean; deleted?: boolean; raw_url?: string; }
export interface ProposedRule { id: number; text: string; scope?: string; quote?: string; rationale?: string; check_cmd?: string; path_glob?: string; status?: string; at?: number; dry_run?: { clean?: boolean; summary?: string; false_positive_count?: number; matches?: unknown[] }; }
export interface TriageCluster { id: string; entity_kind: 'rule' | 'memory'; kind: string; title: string; reason: string; recommended_action: string; merged_text?: string; proposed_scope?: string; items: Array<{ id: number; text: string; scope?: string; overrides?: number }>; }
export interface ActiveRuleItem { id: number; text: string; scope?: string; quote?: string; active?: boolean | number; overrides?: number; hits?: number; }
export interface RightPanelTab { id: string; kind: RightPanelTabKind; title: string; path?: string; taskId?: number; commit?: string; inlineDiff?: string; line?: number; url?: string; subagentId?: string; fromNewTab?: boolean; }
export interface TaskContextMenuState { taskId: number; title: string; isUnread: boolean; x: number; y: number; }
export interface WorkspaceSearchHit { kind: 'prompt' | 'task' | 'outcome' | 'rule' | 'knowledge'; id: string; task_id?: number | null; project?: string; title: string; snippet?: string; matched_in?: string; status?: string; at?: number; }
