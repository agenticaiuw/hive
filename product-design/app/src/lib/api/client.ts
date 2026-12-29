import type { ActiveRuleItem, DevInspectorData, FilePreviewResponse, HiveState, ProjectFilesResponse, ProposedRule, TaskOutcome, TimelinePrompt, TriageCluster, WorkspaceSearchHit } from '../types/hive.js';

let stateEtag = '';
async function reqJson<T>(url: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body && !headers.has('Content-Type') && !(init.body instanceof FormData)) headers.set('Content-Type', 'application/json');
  const res = await fetch(url, { credentials: 'same-origin', ...init, headers });
  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try { const e = (await res.json()) as { error?: string; message?: string }; msg = e.error ?? e.message ?? msg; } catch {}
    throw new Error(msg);
  }
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}
const post = <T>(url: string, body: unknown = {}): Promise<T> => reqJson<T>(url, { method: 'POST', body: JSON.stringify(body) });

export async function fetchDashboardState(force = false): Promise<{ changed: boolean; state?: HiveState }> {
  const headers: Record<string, string> = { 'X-Hive-Tz-Offset': String(-new Date().getTimezoneOffset()) };
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (tz) headers['X-Hive-Tz'] = tz;
  if (!force && stateEtag) headers['If-None-Match'] = stateEtag;
  const res = await fetch('/api/state?view=dashboard', { credentials: 'same-origin', headers });
  if (res.status === 304) return { changed: false };
  if (!res.ok) throw new Error(`Failed to load state (${res.status})`);
  const nextEtag = res.headers.get('etag'); if (nextEtag) stateEtag = nextEtag;
  const raw = (await res.json()) as Partial<HiveState>;
  return { changed: true, state: { projects: raw.projects ?? [], tasks: raw.tasks ?? [], subagents: raw.subagents ?? [], approvals: raw.approvals ?? [], dev_mode: raw.dev_mode } };
}
export const fetchTaskOutcome = (taskId: number): Promise<TaskOutcome> => reqJson(`/api/tasks/${taskId}/outcome`);
export const fetchTaskInspector = (taskId: number): Promise<DevInspectorData> => reqJson(`/api/tasks/${taskId}/inspector`);
export const fetchProjectTimeline = (slug: string): Promise<{ prompts: TimelinePrompt[]; has_more?: boolean }> => reqJson(`/api/projects/${encodeURIComponent(slug)}/timeline`);
export const fetchPromptTrace = (promptId: string): Promise<{ thinking?: unknown[]; steps?: Record<string, unknown>[]; subagents?: Record<string, unknown>[] }> => reqJson(`/api/prompts/${encodeURIComponent(promptId)}/trace`);
export const fetchSubagentHistory = (taskId: number, subId: string, after = 0): Promise<{ id: string; subagent?: Record<string, unknown>; log: Array<Record<string, unknown>>; cursor: number; has_more?: boolean }> =>
  reqJson(`/api/tasks/${taskId}/subagent/${encodeURIComponent(subId)}${after > 0 ? `?after=${after}` : ''}`);
export function fetchFilePreview(o: { path: string; project?: string; baseDir?: string; taskId?: number; commit?: string; workingTree?: boolean }): Promise<FilePreviewResponse> {
  const p = new URLSearchParams({ path: o.path, diff: '1' });
  if (o.project) p.set('project', o.project); if (o.baseDir) p.set('base_dir', o.baseDir);
  if (o.taskId && o.taskId > 0) p.set('task_id', String(o.taskId));
  if (o.commit) p.set('commit', o.commit); if (o.workingTree) p.set('working_tree', '1');
  return reqJson(`/api/file-preview?${p.toString()}`);
}
export const fetchProjectFiles = (slug: string): Promise<ProjectFilesResponse> => reqJson(`/api/projects/${encodeURIComponent(slug)}/files`);
export const runProjectTerminal = (slug: string, command: string): Promise<{ output?: string; stdout?: string; stderr?: string; exit_code?: number }> => post(`/api/projects/${encodeURIComponent(slug)}/terminal`, { command });
export const markTaskReviewed = (taskId: number, reviewed: boolean): Promise<{ ok: boolean }> => post(`/api/tasks/${taskId}/review`, { reviewed });
export const submitTaskClarify = (taskId: number, answer: string, choice?: string): Promise<unknown> => post(`/api/tasks/${taskId}/clarify`, { answer, choice: choice ?? answer });
export const sendTaskMessage = (taskId: number, body: { text: string; follows_up_task_id?: number; model?: string; effort?: string }): Promise<unknown> => post(`/api/tasks/${taskId}/message`, body);
export const createSession = (body: { text: string; project?: string; model?: string; effort?: string }): Promise<{ task_id?: number }> => post('/api/sessions', body);
export const fetchDevMode = (): Promise<{ enabled: boolean }> => reqJson('/api/dev-mode');
export const setDevMode = (enabled: boolean): Promise<{ enabled: boolean }> => post('/api/dev-mode', { enabled });
export const fetchAutonomy = (): Promise<{ autonomy_mode: string; approval_policies: Array<{ tool: string; action: string; allow: boolean }> }> => reqJson('/api/autonomy');
export const setAutonomyMode = (mode: string): Promise<unknown> => post('/api/autonomy', { mode });
export const setApprovalPolicy = (tool: string, action: string, allow: boolean): Promise<unknown> => post('/api/approvals/policy', { tool, action, allow });
export const overrideRule = (ruleId: number): Promise<unknown> => post(`/api/rules/${ruleId}/override`);
export const updateRule = (ruleId: number, patch: { text?: string; scope?: string }): Promise<unknown> => reqJson(`/api/rules/${ruleId}`, { method: 'PATCH', body: JSON.stringify(patch) });
export const deleteRule = (ruleId: number): Promise<unknown> => reqJson(`/api/rules/${ruleId}`, { method: 'DELETE' });
export const archiveMemory = (id: number): Promise<unknown> => post('/api/memory', { action: 'archive', id });
export const fetchActiveRules = (): Promise<ActiveRuleItem[]> => reqJson('/api/rules');
export const fetchProposedRules = (): Promise<ProposedRule[]> => reqJson('/api/rules?status=proposed');
export const confirmRuleProposal = (id: number, patch?: { scope?: string; text?: string }): Promise<unknown> => post(`/api/rules/${id}/confirm`, patch ?? {});
export const dismissRuleProposal = (id: number): Promise<unknown> => post(`/api/rules/${id}/dismiss`);
export const dryRunRuleProposal = (id: number): Promise<{ clean?: boolean; summary?: string; false_positive_count?: number }> => post(`/api/rules/${id}/dry-run`);
export const fetchRuleTriage = (): Promise<{ clusters: TriageCluster[]; total: number }> => reqJson('/api/rules/triage');
export const resolveTriageCluster = (body: { cluster_id: string; action: 'merge' | 'narrow' | 'keep' | 'archive'; member_ids: number[]; merged_text?: string; scope?: string; entity_kind?: 'rule' | 'memory' }): Promise<unknown> => post('/api/rules/triage/resolve', body);
export const fetchAddonsMarketplace = (q = ''): Promise<{ addons?: Array<{ slug: string; title: string; description?: string; installed?: boolean }> }> => reqJson(`/api/addons/marketplace${q ? `?q=${encodeURIComponent(q)}` : ''}`);
export function uploadAttachment(file: File): Promise<{ id?: string; url?: string; path?: string }> { const fd = new FormData(); fd.append('file', file, file.name); return reqJson('/api/files', { method: 'POST', body: fd }); }
export function searchWorkspace(q: string, project?: string, limit = 40, signal?: AbortSignal): Promise<{ query: string; results: WorkspaceSearchHit[] }> { const p = new URLSearchParams({ q, limit: String(limit) }); if (project) p.set('project', project); return reqJson(`/api/search?${p.toString()}`, signal ? { signal } : undefined); }
