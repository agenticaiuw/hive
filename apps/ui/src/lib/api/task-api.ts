import { endTask as clientEnd, fetchOlderDone, fetchProjectFiles, fetchTimeline, markTaskReviewed, parkTask as clientPark, resumeTask as clientResume, uploadAttachment } from './client.js';
import type { ClarifyOption, HiveTask, OutcomeRevision, ProjectFileEntry, TaskClarify, TaskOutcome, TimelinePrompt } from '../types/hive.js';

export interface ClarifyFieldOption { value: string; label: string; detail?: string; recommended?: boolean; }
export interface ClarifyField { [key: string]: unknown; id: string; label: string; kind: 'choice' | 'multi' | 'text' | 'textarea' | 'toggle' | 'confirm'; options?: Array<string | ClarifyFieldOption>; default?: unknown; placeholder?: string; hint?: string; required?: boolean; multiline?: boolean; mono?: boolean; url?: string; url_label?: string; }
export interface ExtendedTaskClarify extends Omit<TaskClarify, 'fields'> { task_id?: number; fields?: Array<ClarifyField | Record<string, unknown>>; options?: Array<string | ClarifyOption>; }
export interface TaskSettingControl { key: string; title: string; detail?: string; section?: string; current_text?: string; target_value?: string; undo_value?: string; active?: boolean; button_label?: string; extra_json?: string; extra?: unknown; }
export interface ExtendedOutcomeRevision extends OutcomeRevision { why?: string; need?: string; }
export interface ExtendedTaskOutcome extends Omit<TaskOutcome, 'clarify' | 'outcome_history'> { quote?: string; depends_on?: number | number[]; depends_on_ids?: number[]; depends_on_titles?: string[]; blocked_by?: number[]; controls?: TaskSettingControl[]; needs_is_error?: boolean; agent_role?: string; agent_kind?: string; agent_name?: string; provider?: string; clarify?: ExtendedTaskClarify | null; outcome_history?: ExtendedOutcomeRevision[]; }
export interface ProviderAccountInfo { id: string; label?: string; signed_in?: boolean; }

async function req<T>(url: string, body?: unknown): Promise<T> {
  const res = await fetch(url, { credentials: 'same-origin', ...(body !== undefined ? { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) } : {}) });
  if (!res.ok) { let m = `Request failed (${res.status})`; try { const e = (await res.json()) as { error?: string; message?: string }; m = e.error ?? e.message ?? m; } catch {} throw new Error(m); }
  return res.status === 204 ? (undefined as T) : ((await res.json()) as T);
}
export const parkTask = (taskId: number): Promise<unknown> => clientPark(taskId);
export const resumeTask = (taskId: number, retry = false): Promise<unknown> => retry ? req(`/api/tasks/${taskId}/resume`, { retry: true }) : clientResume(taskId);
export const endTask = (taskId: number, outcome = 'Completed from Hive'): Promise<unknown> => clientEnd(taskId, outcome);
export const markTaskReviewStatus = (taskId: number, reviewed: boolean): Promise<{ ok: boolean; reviewed_at?: number }> => markTaskReviewed(taskId, reviewed);
export const updateTaskProviderAndResume = (taskId: number, provider: string): Promise<unknown> => req(`/api/tasks/${taskId}/config`, { provider, resume: true });
export const applyTaskSetting = (key: string, value: unknown, extra?: unknown, taskId?: number): Promise<{ ok?: boolean; summary?: string }> => req('/api/settings/apply', { key, value, ...(extra != null ? { extra } : {}), ...(taskId && taskId > 0 ? { task_id: taskId } : {}) });
export const submitStructuredClarify = (taskId: number, payload: { answers?: Record<string, unknown>; answer?: string; choice?: string; detail?: string; option_index?: number | null; custom?: boolean; note?: string; client_msg_id?: string }): Promise<unknown> =>
  req(`/api/tasks/${taskId}/clarify`, { ...payload, client_msg_id: payload.client_msg_id || `cl-${Date.now()}-${Math.random().toString(36).slice(2, 7)}` });
export const fetchTimelinePage = (project: string, beforeAt = 0, limit = 40): Promise<{ project?: string; prompts: TimelinePrompt[]; has_more?: boolean; next_before_at?: number }> => fetchTimeline(project, beforeAt || undefined, limit);
export const fetchOlderDoneTasks = (project: string, beforeId = 0, beforeUpdated = 0, limit = 30): Promise<{ project: string; tasks: HiveTask[]; has_more?: boolean; next_before_id?: number; next_before_updated?: number; total_done?: number }> => fetchOlderDone(project, beforeId || undefined, beforeUpdated || undefined, limit);
export const fetchProjectFileList = async (project: string): Promise<ProjectFileEntry[]> => (project.trim() ? (await fetchProjectFiles(project)).files ?? [] : []);
export const fetchProviderAccounts = async (): Promise<ProviderAccountInfo[]> => { try { return (await req<{ accounts?: ProviderAccountInfo[] }>('/api/accounts')).accounts ?? []; } catch { return []; } };
export function normalizeStoredFileUrl(rawPath: string): string {
  const p = String(rawPath || '').trim().replace(/\\/g, '/');
  if (!p || p.startsWith('/api/files/') || /^https?:\/\//.test(p)) return p;
  if (p.startsWith('api/files/')) return `/${p}`;
  const m = p.match(/(?:^|\/)(?:var\/lib\/hive\/files|\.config\/hive\/attachments|files)\/(.+)$/);
  return m?.[1] && (p.includes('hive') || /^\d+-/.test(m[1])) ? `/api/files/${m[1].replace(/^\/+/, '')}` : p;
}
export async function uploadRawFile(file: File): Promise<{ path: string; url: string; name: string }> {
  const d = await uploadAttachment(file), rawPath = String(d.path || d.url || '');
  return { path: rawPath, url: normalizeStoredFileUrl(rawPath), name: file.name || 'upload' };
}
