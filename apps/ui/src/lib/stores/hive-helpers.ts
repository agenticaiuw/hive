import { HttpError } from '../api/client.js';
import type { HiveApproval, HiveProject, HiveTask, OutboxEntry, ProjectTab, SidebarSessionSummary, TaskOutcome } from '../types/hive.js';
import { cleanLabel, isTaskDone, isTaskInProgress, isTaskNotStarted, isTaskUnread, taskDisplayTime } from '../utils/format.js';

export const OUTBOX_KEY = 'hive.outbox.v1';
export const PAUSED_BY_PROJECT_KEY = 'hive.paused_by_project.v1';
export const TIMELINE_RETRY_BACKOFF_MS = 12_000;
export const STANDALONE_SLUGS = new Set(['', 'general', '_general', 'scratch']);
const TRANSIENT_RE = /dropped|offline|network|failed to fetch|load failed|timeout|timed out|abort|econn|socket|unreachable|connection|refused|unavailable|gateway|\b(?:5\d\d|408|429)\b/i;

export interface TaskStepperSnapshot { taskId: number; projectSlug: string; index: number; total: number; hasPrev: boolean; hasNext: boolean; prevId: number | null; nextId: number | null; ids: number[]; }

export const isOwnerWaiting = (t: Pick<HiveTask, 'status' | 'needs_kind'>): boolean => t.status === 'needs' && t.needs_kind !== 'parent' && t.needs_kind !== 'harness';

export const isTransientOutboxError = (err: unknown): boolean => !err ? false : err instanceof HttpError ? (err.status >= 500 || err.status === 408 || err.status === 429) : (!/too large|cancelled|canceled|validation|invalid|required/i.test(err instanceof Error ? err.message : String(err)) && ((typeof navigator !== 'undefined' && navigator.onLine === false) || TRANSIENT_RE.test(err instanceof Error ? err.message : String(err))));

export function canonicalProjectSlug(raw: string | undefined, projects: HiveProject[] = []): string {
  const trimmed = String(raw ?? '').trim(), low = trimmed.toLowerCase(); if (STANDALONE_SLUGS.has(low)) return '';
  const normPath = trimmed.replace(/^folder:/i, '').replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
  for (const p of projects) { if (!p?.slug) continue; const pl = p.slug.toLowerCase(), nm = String(p.name ?? p.title ?? '').trim().toLowerCase(), paths = [p.path, p.vm_path].map((x) => String(x ?? '').replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase()).filter(Boolean); if (low === pl || (nm && low === nm) || paths.some((pp) => normPath === pp || normPath.startsWith(`${pp}/`))) return p.slug; }
  return trimmed;
}

export function isRowCloud(proj: HiveProject | null, tasks: HiveTask[], vmConnected: boolean): boolean {
  const norm = (v?: string): string => String(v ?? '').trim().toLowerCase(), parseNodes = (raw: string[] | string | undefined): string[] => Array.isArray(raw) ? raw.map((x) => norm(x)).filter(Boolean) : typeof raw === 'string' ? raw.split(/[\s,]+/).map((x) => norm(x)).filter(Boolean) : [];
  for (const t of tasks) { const et = norm(t.execution_target); if (et === 'mac' || et === 'windows') return false; if (et === 'vm' || et === 'cloud') return true; }
  const dev = norm(tasks.find((t) => t.device)?.device); if (dev.includes('cloud') || dev === 'vm' || dev.startsWith('vm ')) return true; if (dev.includes('mac') || dev.includes('windows') || dev.includes('local')) return false;
  const nodes = [...tasks.flatMap((t) => parseNodes(t.nodes)), ...parseNodes(proj?.default_nodes)]; if (nodes.includes('vm')) return true; if (nodes.includes('mac') || nodes.includes('windows')) return false;
  return vmConnected && Boolean(proj?.vm_path && !proj?.path);
}

export const hasOpenClarifyCard = (task: HiveTask | null, outcome: TaskOutcome | null): boolean => { const c = !task || task.status === 'idle' || task.status === 'dropped' ? null : task.status === 'done' ? (outcome?.follow_up ?? task.follow_up) : (outcome?.clarify ?? task.clarify ?? outcome?.follow_up ?? task.follow_up); return Boolean(c && (c.options?.length || c.fields?.length || c.question?.trim())); };
export const makeMsgId = (): string => typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function' ? crypto.randomUUID() : `c-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
export const normTxt = (s: string): string => s.replace(/\s+/g, ' ').trim().toLowerCase();
export const sessionKeyOf = (t: HiveTask): string => t.agent_role === 'external' && t.agent_name ? `x:${t.agent_name}` : Number(t.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t.id}`;
export const readOutbox = (s: Storage | null): OutboxEntry[] => { try { const p = JSON.parse(s?.getItem(OUTBOX_KEY) ?? '[]'); return Array.isArray(p) ? (p as OutboxEntry[]).filter((e) => e?.client_msg_id).slice(-50) : []; } catch { return []; } };
export const defaultSessionTab = (sess: SidebarSessionSummary): ProjectTab => sess.waiting > 0 ? 'not_started' : sess.unreadDone > 0 ? 'done' : sess.working > 0 ? 'in_progress' : (sess.tasks.some(isTaskDone) ? 'done' : 'not_started');

export function buildStandaloneSessions(visibleTasks: HiveTask[], projects: HiveProject[], projectSlugSet: Set<string>, approvals: HiveApproval[], vmConnected: boolean): SidebarSessionSummary[] {
  const groups = new Map<string, HiveTask[]>();
  for (const t of visibleTasks) { const low = canonicalProjectSlug(t.project, projects).toLowerCase(); if (low && projectSlugSet.has(low)) continue; const k = sessionKeyOf(t); groups.set(k, [...(groups.get(k) ?? []), t]); }
  const out: SidebarSessionSummary[] = [];
  for (const [key, list] of groups) {
    const sorted = [...list].sort((a, b) => Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)), rep = sorted.find(isOwnerWaiting) ?? sorted.find((x) => x.status === 'working') ?? sorted[0];
    if (!rep) continue;
    const waitIds = new Set(sorted.filter(isOwnerWaiting).map((x) => x.id)), ids = new Set(sorted.map((x) => x.id));
    out.push({ key, title: cleanLabel(rep.session_title || rep.title || 'Session'), taskId: rep.id, projectSlug: rep.project ?? '', rep, tasks: sorted, waiting: waitIds.size + approvals.filter((a) => a.task_id && ids.has(a.task_id) && !waitIds.has(a.task_id)).length, unreadDone: sorted.filter((x) => isTaskDone(x) && isTaskUnread(x)).length, working: sorted.filter((x) => x.status === 'working').length, hasError: sorted.some((x) => isOwnerWaiting(x) && x.needs_is_error), isCloud: isRowCloud(null, sorted, vmConnected), latest: Math.max(...sorted.map((x) => Number(x.updated ?? x.at ?? 0))) });
  }
  return out.sort((a, b) => b.latest - a.latest || a.title.localeCompare(b.title));
}

export function buildTaskStepper(taskId: number | null, cur: HiveTask | null, projectSlug: string, projectTab: ProjectTab, visibleTasks: HiveTask[], projects: HiveProject[]): TaskStepperSnapshot | null {
  if (!taskId) return null;
  const curCanon = canonicalProjectSlug(cur?.project ?? projectSlug, projects).toLowerCase(), curSess = !curCanon && cur ? sessionKeyOf(cur) : '';
  const matchesTab = (t: HiveTask, tab: ProjectTab): boolean => tab === 'not_started' ? (isTaskNotStarted(t) || t.status === 'needs') : tab === 'in_progress' ? isTaskInProgress(t) : tab === 'done' ? isTaskDone(t) : true;
  const sameProj = visibleTasks.filter((t) => { const tc = canonicalProjectSlug(t.project, projects).toLowerCase(); return curCanon ? tc === curCanon : (!tc && (!curSess || sessionKeyOf(t) === curSess)); });
  const tabScoped = (curCanon || Boolean(curSess)) && projectTab !== 'prompts' && cur && matchesTab(cur, projectTab) ? sameProj.filter((t) => matchesTab(t, projectTab)) : sameProj;
  const sorted = [...tabScoped].sort((a, b) => (projectTab === 'done' ? taskDisplayTime(b) - taskDisplayTime(a) : Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)) || b.id - a.id);
  const ids = sorted.map((t) => t.id); if (!ids.includes(taskId)) ids.unshift(taskId);
  const index = ids.indexOf(taskId), hasPrev = index > 0, hasNext = index >= 0 && index < ids.length - 1;
  return { taskId, projectSlug: curCanon, index, total: ids.length, hasPrev, hasNext, prevId: hasPrev ? (ids[index - 1] ?? null) : null, nextId: hasNext ? (ids[index + 1] ?? null) : null, ids };
}

export function buildProjectWaitingMap(projects: HiveProject[], visibleTasks: HiveTask[], allTasks: HiveTask[], approvals: HiveApproval[]): Record<string, number> {
  const map: Record<string, number> = {};
  for (const p of projects) {
    const low = p.slug.toLowerCase(), pts = visibleTasks.filter((t) => canonicalProjectSlug(t.project, projects).toLowerCase() === low), waitIds = new Set(pts.filter(isOwnerWaiting).map((t) => t.id));
    map[low] = waitIds.size + approvals.filter((a) => { const linked = a.task_id ? allTasks.find((x) => x.id === a.task_id) : null; return canonicalProjectSlug(a.project ?? linked?.project, projects).toLowerCase() === low && (!a.task_id || !waitIds.has(a.task_id)); }).length;
  }
  return map;
}

export function findSubagentRecord(subId: string, subagents: import('../types/hive.js').HiveSubagent[], tasks: HiveTask[], projects: HiveProject[]): { id: string; name: string; task_id?: number; project?: string } | null {
  const raw = String(subId || '').trim(); if (!raw) return null;
  const low = raw.toLowerCase(), stripped = low.replace(/^task[:-]/i, ''), numId = /^\d+$/.test(stripped) ? Number(stripped) : 0;
  const sub = subagents.find((s) => s && (String(s.id || '').toLowerCase() === low || (numId > 0 && (Number(s.task_id) === numId || String(s.id || '').toLowerCase() === stripped || String(s.id || '').toLowerCase() === `task-${numId}`))));
  if (sub) { const lk = (sub.task_id ? tasks.find((t) => t.id === sub.task_id) : null) ?? (sub.parent_task_id ? tasks.find((t) => t.id === sub.parent_task_id) : null), pr = sub.project || lk?.project; return { id: sub.id, name: cleanLabel(sub.name || sub.title || lk?.title || 'Subagent') || 'Subagent', task_id: sub.task_id || (numId > 0 ? numId : undefined), project: pr ? canonicalProjectSlug(pr, projects) : undefined }; }
  const hit = numId > 0 ? (tasks.find((t) => t && t.is_subagent && (t.id === numId || Number(t.agent_id) === numId)) ?? tasks.find((t) => t && (t.id === numId || Number(t.agent_id) === numId))) : tasks.find((t) => t && t.is_subagent && String(t.agent_name || '').toLowerCase() === low);
  return hit ? { id: raw, name: cleanLabel(hit.agent_name || hit.title || 'Subagent') || 'Subagent', task_id: hit.id, project: hit.project ? canonicalProjectSlug(hit.project, projects) : undefined } : null;
}

const stripAttsForReconcile = (raw: string): string => String(raw || '').replace(/^\s*Attachment:\s*.*$/gim, '').replace(/^\s*\[Image\s+\d+(?::[^\]]*)?\]\s*$/gim, '').replace(/!\[[^\]]*\]\([^)\s]+\)/g, '').trim().replace(/\s+/g, ' ').toLowerCase();

export function promptMatchesOptimistic(sp: import('../types/hive.js').TimelinePrompt, op: import('../types/hive.js').TimelinePrompt): boolean {
  if (op.client_msg_id && sp.client_msg_id === op.client_msg_id) return true;
  if (Math.abs(Number(sp.at || 0) - Number(op.at || 0)) >= 300_000) return false;
  const sn = stripAttsForReconcile(sp.text), on = stripAttsForReconcile(op.text);
  const spAtts = (sp as { attachments?: unknown[] }).attachments;
  return sn ? sn === on : (!String(op.text || '').trim() || (Array.isArray(spAtts) && spAtts.length > 0 && !on));
}

export function readPausedByProject(s: Storage | null): Record<string, number[]> {
  try {
    const parsed = JSON.parse(s?.getItem(PAUSED_BY_PROJECT_KEY) ?? '{}');
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: Record<string, number[]> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (!Array.isArray(v)) continue;
      const ids = [...new Set(v.map(Number).filter((id) => Number.isFinite(id) && id > 0))];
      if (ids.length) out[k.toLowerCase()] = ids;
    }
    return out;
  } catch { return {}; }
}

export function writePausedProjectIds(s: Storage | null, slug: string, ids: number[], tasks: HiveTask[], projects: HiveProject[]): number[] {
  const low = slug.trim().toLowerCase(), map = readPausedByProject(s);
  const pausedInProject = new Set(tasks.filter((t) => t && canonicalProjectSlug(t.project, projects).toLowerCase() === low && t.assignee !== 'owner' && !isTaskDone(t) && t.status !== 'dropped' && (t.status === 'idle' || t.status === 'paused')).map((t) => t.id));
  const clean = [...new Set(ids.map(Number).filter((id) => Number.isFinite(id) && id > 0 && pausedInProject.has(id)))];
  if (low) { if (clean.length) map[low] = clean; else delete map[low]; }
  try { if (Object.keys(map).length) s?.setItem(PAUSED_BY_PROJECT_KEY, JSON.stringify(map)); else s?.removeItem(PAUSED_BY_PROJECT_KEY); } catch {}
  return clean;
}

export function resolveProjectResumeTargets(tasks: HiveTask[], projects: HiveProject[], low: string, recorded: number[]): HiveTask[] {
  const recSet = recorded.length ? new Set(recorded) : null;
  return tasks.filter((t) => canonicalProjectSlug(t.project, projects).toLowerCase() === low && (recSet ? (recSet.has(t.id) && (t.status === 'idle' || t.status === 'paused')) : t.status === 'paused'));
}
