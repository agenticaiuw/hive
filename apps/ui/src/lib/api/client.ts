import type { ComposerRuntimeAccount, ComposerRuntimeCatalog } from '../types/composer.js';
import type { ActiveRuleItem, CommitDiffResponse, DevInspectorData, DirectSubagentResponse, FilePreviewResponse, HiveState, HiveSubagent, HiveTask, ProjectFilesResponse, ProposedRule, TaskOutcome, TimelinePrompt, TriageCluster, WorkspaceSearchHit } from '../types/hive.js';

export class HttpError extends Error { readonly status: number; constructor(message: string, status: number) { super(message); this.name = 'HttpError'; this.status = status; } }
let stateEtag = '';
const timelineEtags = new Map<string, string>(), outcomeEtags = new Map<number, string>();
export const resetTimelineEtags = (project?: string): void => {
  if (project) timelineEtags.delete(project.trim().toLowerCase());
  else timelineEtags.clear();
};
export const resetOutcomeEtags = (taskId?: number): void => {
  if (taskId) outcomeEtags.delete(taskId);
  else outcomeEtags.clear();
};
export const resetDashboardEtag = (): void => { stateEtag = ''; };
export const resetStateEtag = (): void => { stateEtag = ''; resetTimelineEtags(); resetOutcomeEtags(); };
const isBinary = (b: BodyInit | null | undefined): boolean => Boolean(b && ((typeof Blob !== 'undefined' && b instanceof Blob) || (typeof FormData !== 'undefined' && b instanceof FormData) || b instanceof ArrayBuffer || ArrayBuffer.isView(b)));
async function reqJson<T>(url: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers);
  if (init?.body && !headers.has('Content-Type') && !isBinary(init.body)) headers.set('Content-Type', 'application/json');
  const res = await fetch(url, { credentials: 'same-origin', ...init, headers });
  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try { const e = (await res.json()) as { error?: string; message?: string }; msg = e.error ?? e.message ?? msg; } catch {}
    throw new HttpError(msg, res.status);
  }
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}
const post = <T>(url: string, body: unknown = {}): Promise<T> => reqJson<T>(url, { method: 'POST', body: JSON.stringify(body) });
const postFb = async (a: string, b: string): Promise<unknown> => { try { return await post(a, {}); } catch (e) { if (e instanceof HttpError && (e.status === 404 || e.status === 405)) return post(b, {}); throw e; } };

function normalizeSubagents(rawSubagents: HiveSubagent[] | undefined, rawTasks: HiveTask[]): HiveSubagent[] {
  const out: HiveSubagent[] = [];
  const seenIds = new Set<string>(), seenTaskIds = new Set<number>();
  const taskById = new Map<number, HiveTask>();
  for (const t of rawTasks) if (t && Number(t.id) > 0) taskById.set(Number(t.id), t);
  const markSeen = (id: string, tid: number): void => {
    seenIds.add(id.toLowerCase());
    if (tid > 0) { seenTaskIds.add(tid); seenIds.add(`task-${tid}`); seenIds.add(String(tid)); }
  };
  for (const s of rawSubagents ?? []) {
    if (!s) continue;
    const rawId = String(s.id || (Number(s.task_id) > 0 ? `task-${s.task_id}` : '')).trim();
    if (!rawId) continue;
    const stripped = rawId.replace(/^task[:-]/i, '');
    const tid = Number(s.task_id || 0) || (/^\d+$/.test(stripped) ? Number(stripped) : 0);
    if (seenIds.has(rawId.toLowerCase()) || (tid > 0 && seenTaskIds.has(tid))) continue;
    const linked = (tid > 0 ? taskById.get(tid) : undefined) ?? (Number(s.parent_task_id) > 0 ? taskById.get(Number(s.parent_task_id)) : undefined);
    out.push({ ...s, id: rawId, ...(tid > 0 && !s.task_id ? { task_id: tid } : {}), project: s.project ?? linked?.project, parent_task_id: s.parent_task_id ?? linked?.parent_task_id });
    markSeen(rawId, tid);
  }
  for (const t of rawTasks) {
    if (!t || t.status === 'dropped') continue;
    const isSub = Boolean(t.is_subagent || Number(t.parent_task_id) > 0 || t.agent_role === 'subagent' || t.mode === 'subagent');
    if (!isSub) continue;
    const synId = `task-${t.id}`;
    if (seenTaskIds.has(t.id) || seenIds.has(synId) || seenIds.has(String(t.id))) continue;
    const tx = t as HiveTask & { model?: string; effort?: string; name?: string };
    const parent = Number(t.parent_task_id) > 0 ? taskById.get(Number(t.parent_task_id)) : undefined;
    out.push({
      id: synId, task_id: t.id, parent_task_id: t.parent_task_id, project: t.project ?? parent?.project,
      name: t.agent_name || tx.name || t.title || `Subagent #${t.id}`, title: t.title, status: t.status || 'done',
      model: t.agent_model ?? tx.model, effort: t.agent_effort ?? tx.effort, activity: t.progress, summary: t.outcome, prompt: t.quote,
      why: t.why, need: t.need, needs_kind: t.needs_kind, needs_is_error: t.needs_is_error, human_required: t.human_required, has_pending_approval: t.has_pending_approval,
      updated: t.updated ?? t.completed_at ?? t.at, at: t.at,
    });
    markSeen(synId, t.id);
  }
  return out;
}

export async function fetchDashboardState(force = false): Promise<{ changed: boolean; state?: HiveState }> {
  const headers: Record<string, string> = { 'X-Hive-Tz-Offset': String(-new Date().getTimezoneOffset()) };
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (tz) headers['X-Hive-Tz'] = tz;
  if (!force && stateEtag) headers['If-None-Match'] = stateEtag;
  const res = await fetch('/api/state?view=dashboard', { credentials: 'same-origin', headers });
  if (res.status === 304) return { changed: false };
  if (!res.ok) throw new HttpError(`Failed to load state (${res.status})`, res.status);
  const nextEtag = res.headers.get('etag'); if (nextEtag) stateEtag = nextEtag;
  const raw = (await res.json()) as Partial<HiveState> & { developer_mode?: boolean; dev_mode?: boolean };
  const devFlag = raw.developer_mode ?? raw.dev_mode, tasks = raw.tasks ?? [];
  return { changed: true, state: { projects: raw.projects ?? [], tasks, subagents: normalizeSubagents(raw.subagents, tasks), approvals: raw.approvals ?? [], nodes: raw.nodes ?? [], developer_mode: devFlag, dev_mode: devFlag, now: raw.now, home_waiting_count: raw.home_waiting_count, waiting_counts: raw.waiting_counts } };
}
export type TaskOutcomeFetchResult = { notModified: true } | (TaskOutcome & { notModified?: false });
export async function fetchTaskOutcome(taskId: number, opts?: { etag?: string; force?: boolean; signal?: AbortSignal }): Promise<TaskOutcomeFetchResult> {
  const headers: Record<string, string> = {};
  const etag = opts?.force ? '' : (opts?.etag ?? outcomeEtags.get(taskId) ?? '');
  if (etag) headers['If-None-Match'] = etag;
  const res = await fetch(`/api/tasks/${taskId}/outcome`, {
    credentials: 'same-origin',
    ...(Object.keys(headers).length ? { headers } : {}),
    ...(opts?.signal ? { signal: opts.signal } : {}),
  });
  if (res.status === 304) return { notModified: true };
  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try { const e = (await res.json()) as { error?: string; message?: string }; msg = e.error ?? e.message ?? msg; } catch {}
    throw new HttpError(msg, res.status);
  }
  const nextEtag = res.headers?.get?.('etag');
  if (nextEtag) outcomeEtags.set(taskId, nextEtag);
  return (await res.json()) as TaskOutcome;
}
export const fetchTaskInspector = (taskId: number): Promise<DevInspectorData> => reqJson(`/api/tasks/${taskId}/inspector`);
export async function fetchTimeline(project: string, beforeAt?: number, limit = 40, force = false): Promise<{ changed?: boolean; project?: string; prompts: TimelinePrompt[]; has_more?: boolean; next_before_at?: number }> {
  const q = new URLSearchParams();
  if (limit > 0) q.set('limit', String(limit));
  if (beforeAt && beforeAt > 0) q.set('before_at', String(beforeAt));
  const url = `/api/projects/${encodeURIComponent(project)}/timeline${q.toString() ? `?${q}` : ''}`;
  const key = project.trim().toLowerCase(), isLatest = !(beforeAt && beforeAt > 0);
  const headers: Record<string, string> = {};
  if (isLatest && !force) { const etag = timelineEtags.get(key); if (etag) headers['If-None-Match'] = etag; }
  const res = await fetch(url, { credentials: 'same-origin', ...(Object.keys(headers).length ? { headers } : {}) });
  if (res.status === 304) return { changed: false, prompts: [] };
  if (!res.ok) {
    let msg = `Request failed (${res.status})`;
    try { const e = (await res.json()) as { error?: string; message?: string }; msg = e.error ?? e.message ?? msg; } catch {}
    throw new HttpError(msg, res.status);
  }
  if (isLatest) { const nextEtag = res.headers?.get?.('etag'); if (nextEtag) timelineEtags.set(key, nextEtag); }
  const data = (await res.json()) as { project?: string; prompts?: TimelinePrompt[]; has_more?: boolean; next_before_at?: number };
  return { ...data, changed: true, prompts: Array.isArray(data.prompts) ? data.prompts : [] };
}
export const fetchProjectTimeline = (slug: string, beforeAt?: number): Promise<{ changed?: boolean; prompts: TimelinePrompt[]; has_more?: boolean }> => fetchTimeline(slug, beforeAt);
export const fetchOlderDone = (project: string, beforeId?: number, beforeUpdated?: number, limit = 30): Promise<{ project: string; tasks: HiveTask[]; has_more?: boolean; next_before_id?: number; next_before_updated?: number; total_done?: number }> => { const q = new URLSearchParams({ limit: String(limit) }); if (beforeId && beforeId > 0) q.set('before_id', String(beforeId)); if (beforeUpdated && beforeUpdated > 0) q.set('before_updated', String(beforeUpdated)); return reqJson(`/api/projects/${encodeURIComponent(project)}/done?${q}`); };
export const fetchPromptTrace = (promptId: string): Promise<{ thinking?: unknown[]; steps?: Record<string, unknown>[]; subagents?: Record<string, unknown>[] }> => reqJson(`/api/prompts/${encodeURIComponent(promptId)}/trace`);
export const fetchSubagentHistory = (taskId: number, subId: string, after = 0): Promise<{ id: string; subagent?: Record<string, unknown>; log: Array<Record<string, unknown>>; cursor: number; has_more?: boolean }> =>
  reqJson(`/api/tasks/${taskId}/subagent/${encodeURIComponent(subId)}${after > 0 ? `?after=${after}` : ''}`);
export const fetchSubagentById = (subId: string, after = 0): Promise<DirectSubagentResponse> => reqJson(`/api/subagents/${encodeURIComponent(subId)}${after > 0 ? `?after=${after}` : ''}`);
export async function fetchCommitDiff(slug: string, sha: string): Promise<CommitDiffResponse> {
  const s = String(slug || '').trim(), h = encodeURIComponent(String(sha || '').trim());
  if (!s) return reqJson<CommitDiffResponse>(`/api/commits/${h}`);
  try { return await reqJson<CommitDiffResponse>(`/api/projects/${encodeURIComponent(s)}/commits/${h}`); } catch (e) { if (e instanceof HttpError && e.status === 404) return reqJson<CommitDiffResponse>(`/api/commits/${h}`); throw e; }
}
export function fetchFilePreview(o: { path: string; project?: string; baseDir?: string; taskId?: number; commit?: string; workingTree?: boolean }): Promise<FilePreviewResponse> {
  const p = new URLSearchParams({ path: o.path, diff: '1' });
  if (o.project) p.set('project', o.project); if (o.baseDir) p.set('base_dir', o.baseDir);
  if (o.taskId && o.taskId > 0) p.set('task_id', String(o.taskId));
  if (o.commit) p.set('commit', o.commit); if (o.workingTree) p.set('working_tree', '1');
  return reqJson(`/api/file-preview?${p.toString()}`);
}
export const fetchProjectFiles = (slug: string): Promise<ProjectFilesResponse> => reqJson(`/api/projects/${encodeURIComponent(slug)}/files`);
export const runProjectTerminal = (slug: string, command: string): Promise<{ output?: string; stdout?: string; stderr?: string; exit_code?: number }> => post(`/api/projects/${encodeURIComponent(slug)}/terminal`, { command });
export const markTaskReviewed = (taskId: number, reviewed: boolean): Promise<{ ok: boolean; reviewed_at?: number }> => post(`/api/tasks/${taskId}/review`, { reviewed });
export const submitTaskClarify = (taskId: number, answer: string, choice?: string, clientMsgId?: string): Promise<unknown> => post(`/api/tasks/${taskId}/clarify`, { answer, choice: choice ?? answer, ...(clientMsgId ? { client_msg_id: clientMsgId } : {}) });
export const sendTaskMessage = (taskId: number, body: { text: string; follows_up_task_id?: number; target_task_id?: number; queue?: boolean; client_msg_id?: string; attachment_ids?: string[]; provider?: string; model?: string; effort?: string; delivery?: string }): Promise<unknown> => post(`/api/tasks/${taskId}/message`, body);
export const createSession = (body: { text: string; prompt?: string; project?: string; folder?: string; client_msg_id?: string; attachment_ids?: string[]; provider?: string; model?: string; effort?: string }): Promise<{ task_id?: number; id?: number }> => post('/api/sessions', body);
export const updateTaskConfig = (taskId: number, patch: { provider?: string; model?: string; effort?: string; resume?: boolean }): Promise<{ ok?: boolean; provider?: string; model?: string; effort?: string; resumed?: boolean }> => post(`/api/tasks/${taskId}/config`, patch);
export async function fetchRuntimeCatalog(): Promise<ComposerRuntimeCatalog> {
  const [accRes, modRes] = await Promise.all([
    reqJson<{ accounts?: ComposerRuntimeAccount[]; efforts?: Record<string, Record<string, string[]>> }>('/api/accounts').catch(() => ({ accounts: [] as ComposerRuntimeAccount[], efforts: {} as Record<string, Record<string, string[]>> })),
    reqJson<Record<string, string[]>>('/api/models').catch(() => ({} as Record<string, string[]>)),
  ]);
  return {
    accounts: Array.isArray(accRes?.accounts) ? accRes.accounts : [],
    models: modRes && typeof modRes === 'object' && !Array.isArray(modRes) ? modRes : {},
    efforts: accRes?.efforts && typeof accRes.efforts === 'object' ? accRes.efforts : {},
  };
}
export const fetchDevMode = async (): Promise<{ enabled: boolean; developer_mode: boolean }> => { const r = await reqJson<{ enabled?: boolean; developer_mode?: boolean; dev_mode?: boolean }>('/api/dev-mode'); const v = Boolean(r.developer_mode ?? r.enabled ?? r.dev_mode); return { enabled: v, developer_mode: v }; };
export const setDevMode = async (enabled: boolean): Promise<{ enabled: boolean; developer_mode: boolean }> => { const r = await post<{ enabled?: boolean; developer_mode?: boolean; dev_mode?: boolean }>('/api/dev-mode', { enabled, developer_mode: enabled }); const v = Boolean(r.developer_mode ?? r.enabled ?? r.dev_mode ?? enabled); return { enabled: v, developer_mode: v }; };
export const fetchAutonomy = (): Promise<{ autonomy_mode: string; approval_policies: Array<{ tool: string; action: string; allow: boolean }> }> => reqJson('/api/autonomy');
export const setAutonomyMode = (mode: string): Promise<unknown> => post('/api/autonomy', { mode });
export const setApprovalPolicy = (tool: string, action: string, allow: boolean): Promise<unknown> => post('/api/approvals/policy', { tool, action, allow });
export const overrideRule = (ruleId: number): Promise<unknown> => post(`/api/rules/${ruleId}/override`);
export const updateRule = (ruleId: number, patch: { text?: string; scope?: string }): Promise<unknown> => reqJson(`/api/rules/${ruleId}`, { method: 'PUT', body: JSON.stringify(patch) });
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
async function fileToBase64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let bin = '';
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
}
export async function uploadAttachment(file: File): Promise<{ id?: string; url?: string; path?: string }> {
  const url = `/api/files?name=${encodeURIComponent(file.name || 'upload')}&node=dashboard`;
  if (typeof window !== 'undefined' && window.location?.protocol === 'hive-app:') return reqJson(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ data: await fileToBase64(file) }) });
  return reqJson(url, { method: 'POST', headers: { 'Content-Type': file.type || 'application/octet-stream' }, body: file });
}
export const uploadFile = uploadAttachment;
export function searchWorkspace(q: string, project?: string, limit = 40, signal?: AbortSignal): Promise<{ query: string; results: WorkspaceSearchHit[] }> { const p = new URLSearchParams({ q, limit: String(limit) }); if (project) p.set('project', project); return reqJson(`/api/search?${p.toString()}`, signal ? { signal } : undefined); }
export const checkAuthMe = (): Promise<{ ok: boolean; version?: string }> => reqJson('/api/me');
export const loginWithKey = (key = ''): Promise<{ ok: boolean }> => { const k = key.trim(); return post('/api/login', k ? { token: k, key: k } : {}); };
export const parkTask = (id: number): Promise<unknown> => postFb(`/api/tasks/${id}/park`, `/api/tasks/${id}/pause`);
export const resumeTask = (id: number): Promise<unknown> => postFb(`/api/tasks/${id}/resume`, `/api/tasks/${id}/start`);
export const endTask = (id: number, outcome = 'Completed from Hive'): Promise<unknown> => post(`/api/tasks/${id}/end`, { done: true, manual: true, outcome });
export const markAllDoneRead = (project?: string, agentId?: number): Promise<{ ok?: boolean; updated?: number }> => post('/api/tasks/mark-all-read', { ...(project ? { project } : {}), ...(agentId && agentId > 0 ? { agent_id: agentId } : {}) });
export const transferSession = (taskId: number, targetNode: string, reason = ''): Promise<unknown> => post(`/api/tasks/${taskId}/handoff-node`, { target: targetNode, ...(reason ? { reason } : {}) });
export const transferSessionRunner = (taskId: number, target: 'hive' | 'external', harness = 'antigravity'): Promise<{ ok?: boolean; cli_command?: string; message?: string }> => post(`/api/sessions/${taskId}/transfer`, target === 'hive' ? { target, resume: true } : { target, harness });
export const assignFolder = (taskId: number, folder: string, node = 'mac'): Promise<unknown> => post(`/api/tasks/${taskId}/assign-folder`, { folder, path: folder, node });
export const archiveProject = (slug: string): Promise<unknown> => post(`/api/projects/${encodeURIComponent(slug)}/archive`, { slug });
export const retireSession = (taskId: number): Promise<unknown> => post(`/api/tasks/${taskId}/drop`, {});
export const archiveTask = (taskId: number): Promise<{ ok?: boolean; archived?: boolean; task_id?: number }> => post(`/api/tasks/${taskId}/archive`, {});
export const pinTask = (taskId: number, pinned: boolean): Promise<unknown> => post(`/api/tasks/${taskId}/pin`, { pinned });
export const respondApproval = (id: string, decision: 'approve' | 'comment' | 'ignore', comment = ''): Promise<unknown> => post(`/api/approvals/${encodeURIComponent(id)}/decide`, { action: decision, decision, approved: decision === 'approve', comment });
