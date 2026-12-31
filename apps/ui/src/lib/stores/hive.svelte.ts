import { archiveProject, assignFolder, checkAuthMe, createSession, endTask, fetchDashboardState, fetchDevMode, fetchOlderDone, fetchRuntimeCatalog, fetchTaskOutcome, fetchTimeline, HttpError, loginWithKey, markAllDoneRead, markTaskReviewed, parkTask, pinTask, resetStateEtag, resetTimelineEtags, respondApproval, resumeTask, retireSession, sendTaskMessage, setDevMode as apiSetDevMode, submitTaskClarify, transferSession, transferSessionRunner, updateTaskConfig, uploadAttachment } from '../api/client.js';
import { hiveNative } from '../bridge.js';
import type { ComposerRuntimeCatalog, ComposerRuntimeSelection, ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../types/composer.js';
import type { AuthStatus, HiveApproval, HiveProject, HiveState, HiveSubagent, HiveTask, MainRoute, OutboxEntry, ProjectTab, SettingsTab, SidebarSessionSummary, TaskContextMenuState, TaskOutcome, TimelinePrompt } from '../types/hive.js';
import { EMPTY_RUNTIME_CATALOG, loadSavedRuntimeSelection, normalizeProviderId, saveRuntimeSelection } from '../utils/composer-runtime.js';
import { formatLocalPathRef } from '../utils/inline-quotes.js';
import { readActiveDrafts, sameActiveDrafts, type ActiveDrafts } from '../utils/drafts.js';
import { cleanLabel, isTaskDone, isTaskInProgress, isTaskNotStarted, isTaskUnread, projectLabel, taskDisplayTime } from '../utils/format.js';

const OUTBOX_KEY = 'hive.outbox.v1', STANDALONE_SLUGS = new Set(['', 'general', '_general', 'scratch']);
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
const makeMsgId = (): string => typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function' ? crypto.randomUUID() : `c-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
const normTxt = (s: string): string => s.replace(/\s+/g, ' ').trim().toLowerCase(), sessionKeyOf = (t: HiveTask): string => t.agent_role === 'external' && t.agent_name ? `x:${t.agent_name}` : Number(t.agent_id) > 0 ? `a:${t.agent_id}` : `t:${t.id}`;
const readOutbox = (s: Storage | null): OutboxEntry[] => { try { const p = JSON.parse(s?.getItem(OUTBOX_KEY) ?? '[]'); return Array.isArray(p) ? (p as OutboxEntry[]).filter((e) => e?.client_msg_id).slice(-50) : []; } catch { return []; } };

export function createHiveStore(storage: Storage | null = typeof localStorage !== 'undefined' ? localStorage : null) {
  let state = $state<HiveState>({ projects: [], tasks: [], subagents: [], approvals: [], nodes: [] }), authStatus = $state<AuthStatus>('authenticated'), authError = $state('');
  let route = $state<MainRoute>('home'), projectSlug = $state(''), projectTab = $state<ProjectTab>('prompts');
  let selectedTaskId = $state<number | null>(null), fallbackTask = $state<HiveTask | null>(null), settingsTab = $state<SettingsTab>('general'), settingsFocus = $state(''), settingsFocusSeq = $state(0);
  let devMode = $state(false), loading = $state(true), error = $state(''), now = $state(Date.now());
  let contextMenu = $state<TaskContextMenuState | null>(null), lightbox = $state<{ src: string; alt: string } | null>(null);
  let focusedSubagent = $state<{ id: string; name: string } | null>(null);
  let outcomeCache = $state<Record<number, TaskOutcome>>({}), outcomeLoading = $state<Record<number, boolean>>({});
  const initialOutbox = readOutbox(storage), initialOpt: Record<string, TimelinePrompt[]> = {};
  for (const e of initialOutbox) { if (!e.scopeKey) continue; const cur = initialOpt[e.scopeKey] ?? []; if (!cur.some((p) => p.client_msg_id === e.client_msg_id)) initialOpt[e.scopeKey] = [...cur, { id: `opt:${e.client_msg_id}`, client_msg_id: e.client_msg_id, at: e.at, text: e.text, who: 'owner', tasks: [], _optimistic: true, _offlineQueued: true, _outboxId: e.id, _outboxError: e.lastError }]; }
  let timelineCache = $state<Record<string, TimelinePrompt[]>>({}), optimisticByScope = $state<Record<string, TimelinePrompt[]>>(initialOpt);
  let timelineRefreshedAt: Record<string, number> = {};
  const timelineInFlight = new Map<string, Promise<void>>(), timelinePending = new Map<string, { force: boolean; promise: Promise<void> }>();
  let stateMutationEpoch = 0; const pendingArchivedSlugs = new Set<string>();
  let outboxEntries = $state<OutboxEntry[]>(initialOutbox), qSeq = 0, pendingQuote = $state<{ seq: number; quote: InlineQuotePayload } | null>(null), flushingOutbox: Promise<number> | null = null;
  let runtimeCatalog = $state<ComposerRuntimeCatalog>(EMPTY_RUNTIME_CATALOG), runtimeSelection = $state<ComposerRuntimeSelection>(loadSavedRuntimeSelection(storage)), pollingProviders = false;
  let draftSnapshot = $state<ActiveDrafts>(readActiveDrafts(storage));
  const lastViewByProject: Record<string, { tab: ProjectTab; taskId: number | null }> = {};
  const viewKey = (slug: string): string => (canonicalProjectSlug(slug, state.projects) || slug).trim().toLowerCase();
  const rememberProjectView = (slug = projectSlug, tab = projectTab, taskId = selectedTaskId): void => { const k = viewKey(slug); if (k) lastViewByProject[k] = { tab, taskId }; };
  const refreshDrafts = (): void => { const next = readActiveDrafts(storage); if (!sameActiveDrafts(draftSnapshot, next)) draftSnapshot = next; };
  const persistOutbox = (next: OutboxEntry[]): void => { outboxEntries = next.slice(-50); try { storage?.setItem(OUTBOX_KEY, JSON.stringify(outboxEntries)); } catch {} };

  const visibleTasks = $derived(state.tasks.filter((t) => t && t.status !== 'dropped' && t.assignee !== 'owner' && !t.is_subagent && (!t.is_system_service || t.status === 'needs')));
  const vmConnected = $derived(Boolean(state.nodes?.some((n) => n.kind === 'vm' && n.online !== false)));
  const projects = $derived<HiveProject[]>(state.projects.filter((p) => p && String(p.status ?? '').toLowerCase() !== 'archived' && p.slug && !STANDALONE_SLUGS.has(p.slug.toLowerCase()) && p.has_folder !== false));
  const projectSlugSet = $derived(new Set(projects.map((p) => p.slug.toLowerCase())));
  const activeProject = $derived(projects.find((p) => p.slug.toLowerCase() === projectSlug.toLowerCase()) ?? null);
  const projectTasks = $derived(projectSlug ? visibleTasks.filter((t) => canonicalProjectSlug(t.project, state.projects).toLowerCase() === canonicalProjectSlug(projectSlug, state.projects).toLowerCase()) : []);
  const selectedTask = $derived.by<HiveTask | null>(() => {
    if (!selectedTaskId) return null;
    const hit = state.tasks.find((t) => t.id === selectedTaskId);
    const out = outcomeCache[selectedTaskId];
    const candidate: HiveTask | null = hit ? hit : out ? { ...out, project: out.project ?? fallbackTask?.project } : (fallbackTask?.id === selectedTaskId ? fallbackTask : null);
    if (!candidate) return null;
    if (route === 'project' && projectSlug) {
      const curCanon = canonicalProjectSlug(projectSlug, state.projects).toLowerCase();
      const taskCanon = canonicalProjectSlug(candidate.project, state.projects).toLowerCase();
      if (curCanon && (taskCanon ? taskCanon !== curCanon : Boolean(hit || out))) return null;
    }
    return candidate;
  });
  const standaloneSessions = $derived.by<SidebarSessionSummary[]>(() => {
    const groups = new Map<string, HiveTask[]>();
    for (const t of visibleTasks) { const low = canonicalProjectSlug(t.project, state.projects).toLowerCase(); if (low && projectSlugSet.has(low)) continue; const k = sessionKeyOf(t); groups.set(k, [...(groups.get(k) ?? []), t]); }
    const out: SidebarSessionSummary[] = [];
    for (const [key, list] of groups) { const sorted = [...list].sort((a, b) => Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)), rep = sorted.find(isOwnerWaiting) ?? sorted.find((x) => x.status === 'working') ?? sorted[0]; if (!rep) continue; const waitIds = new Set(sorted.filter(isOwnerWaiting).map((x) => x.id)), ids = new Set(sorted.map((x) => x.id)); out.push({ key, title: cleanLabel(rep.session_title || rep.title || 'Session'), taskId: rep.id, projectSlug: rep.project ?? '', rep, tasks: sorted, waiting: waitIds.size + state.approvals.filter((a) => a.task_id && ids.has(a.task_id) && !waitIds.has(a.task_id)).length, unreadDone: sorted.filter((x) => isTaskDone(x) && isTaskUnread(x)).length, working: sorted.filter((x) => x.status === 'working').length, hasError: sorted.some((x) => isOwnerWaiting(x) && x.needs_is_error), isCloud: isRowCloud(null, sorted, vmConnected), latest: Math.max(...sorted.map((x) => Number(x.updated ?? x.at ?? 0))) }); }
    return out.sort((a, b) => b.latest - a.latest || a.title.localeCompare(b.title));
  });
  const projectWaitingBySlug = $derived.by<Record<string, number>>(() => {
    const map: Record<string, number> = {};
    for (const p of projects) { const low = p.slug.toLowerCase(), pts = visibleTasks.filter((t) => canonicalProjectSlug(t.project, state.projects).toLowerCase() === low), waitIds = new Set(pts.filter(isOwnerWaiting).map((t) => t.id)); map[low] = waitIds.size + state.approvals.filter((a) => { const linked = a.task_id ? state.tasks.find((x) => x.id === a.task_id) : null; return canonicalProjectSlug(a.project ?? linked?.project, state.projects).toLowerCase() === low && (!a.task_id || !waitIds.has(a.task_id)); }).length; }
    return map;
  });
  const homeWaitingCount = $derived(Object.values(projectWaitingBySlug).reduce((a, b) => a + b, 0) + standaloneSessions.reduce((a, s) => a + s.waiting, 0));
  const projectDraftSlugs = $derived.by<ReadonlySet<string>>(() => {
    const out = new Set<string>();
    for (const raw of draftSnapshot.projectSlugs) {
      const k = canonicalProjectSlug(raw, state.projects).toLowerCase() || raw.toLowerCase();
      if (k) out.add(k);
    }
    for (const t of visibleTasks) {
      if (!draftSnapshot.taskIds.has(t.id)) continue;
      const k = canonicalProjectSlug(t.project, state.projects).toLowerCase();
      if (k) out.add(k);
    }
    return out;
  });
  const activeTabDrafts = $derived.by<Partial<Record<ProjectTab, boolean>>>(() => {
    if (!projectSlug) return {};
    const curLow = viewKey(projectSlug);
    return {
      prompts: projectDraftSlugs.has(curLow) && [...draftSnapshot.projectSlugs].some((s) => (canonicalProjectSlug(s, state.projects).toLowerCase() || s.toLowerCase()) === curLow),
      not_started: projectTasks.some((t) => (isTaskNotStarted(t) || t.status === 'needs') && draftSnapshot.taskIds.has(t.id)),
      in_progress: projectTasks.some((t) => isTaskInProgress(t) && draftSnapshot.taskIds.has(t.id)),
      done: projectTasks.some((t) => isTaskDone(t) && draftSnapshot.taskIds.has(t.id)),
    };
  });
  function getTaskStepper(taskId: number | null = selectedTaskId): TaskStepperSnapshot | null {
    if (!taskId) return null;
    const cur = state.tasks.find((t) => t.id === taskId) ?? (fallbackTask?.id === taskId ? fallbackTask : null), curCanon = canonicalProjectSlug(cur?.project ?? projectSlug, state.projects).toLowerCase(), curSess = !curCanon && cur ? sessionKeyOf(cur) : '';
    const matchesTab = (t: HiveTask, tab: ProjectTab): boolean => tab === 'not_started' ? (isTaskNotStarted(t) || t.status === 'needs') : tab === 'in_progress' ? isTaskInProgress(t) : tab === 'done' ? isTaskDone(t) : true;
    const sameProj = visibleTasks.filter((t) => { const tc = canonicalProjectSlug(t.project, state.projects).toLowerCase(); return curCanon ? tc === curCanon : (!tc && (!curSess || sessionKeyOf(t) === curSess)); });
    const tabScoped = curCanon && projectTab !== 'prompts' && cur && matchesTab(cur, projectTab) ? sameProj.filter((t) => matchesTab(t, projectTab)) : sameProj;
    const sorted = [...tabScoped].sort((a, b) => (projectTab === 'done' ? taskDisplayTime(b) - taskDisplayTime(a) : Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)) || b.id - a.id);
    const ids = sorted.map((t) => t.id); if (!ids.includes(taskId)) ids.unshift(taskId);
    const index = ids.indexOf(taskId), hasPrev = index > 0, hasNext = index >= 0 && index < ids.length - 1;
    return { taskId, projectSlug: curCanon, index, total: ids.length, hasPrev, hasNext, prevId: hasPrev ? (ids[index - 1] ?? null) : null, nextId: hasNext ? (ids[index + 1] ?? null) : null, ids };
  }
  const taskStepper = $derived(getTaskStepper(selectedTaskId));
  const stepTask = (delta: -1 | 1): number | null => { const s = getTaskStepper(selectedTaskId), tid = delta < 0 ? s?.prevId : s?.nextId; if (!tid) return null; openTask(tid); return tid; };
  const projectLabelFor = (slug?: string): string => { if (!slug) return ''; const hit = projects.find((p) => p.slug.toLowerCase() === slug.toLowerCase()); return hit ? projectLabel(hit) : cleanLabel(slug); };
  const desiredBrowserHash = (): string => {
    if (route === 'project') {
      if (selectedTask) return `#task=${selectedTask.id}`;
      if (projectSlug) return `#project=${encodeURIComponent(projectSlug)}`;
    }
    return '';
  };
  function syncBrowserHash(mode: 'replace' | 'push' = 'replace'): void {
    if (typeof window === 'undefined' || !window.location || typeof window.history?.replaceState !== 'function') return;
    const nextHash = desiredBrowserHash(), curHash = window.location.hash || '';
    if (curHash === nextHash) return;
    const base = `${window.location.pathname || '/'}${window.location.search || ''}`;
    try {
      if (mode === 'push' && typeof window.history.pushState === 'function') window.history.pushState(window.history.state, '', `${base}${nextHash}`);
      else window.history.replaceState(window.history.state, '', `${base}${nextHash}`);
    } catch {}
  }
  const canQueueComposer = $derived(focusedSubagent ? state.subagents.some((s) => s.id === focusedSubagent?.id && s.status === 'working') : selectedTask ? selectedTask.status === 'working' : route === 'project' && Boolean(projectSlug) && projectTasks.some((t) => t.status === 'working'));
  const composerTarget = $derived.by<ComposerTarget>(() => {
    if (focusedSubagent) {
      const proj = projectSlug ? projectLabelFor(projectSlug) : '';
      return { kind: 'subagent', subagentId: focusedSubagent.id, name: focusedSubagent.name, ...(proj ? { project: proj } : {}) };
    }
    if (route === 'project' && selectedTask) {
      const taskSlug = canonicalProjectSlug(selectedTask.project || projectSlug, state.projects), proj = taskSlug ? projectLabelFor(taskSlug) : '', out = outcomeCache[selectedTask.id], openCl = selectedTask.status === 'done' ? null : (out?.clarify ?? selectedTask.clarify ?? null);
      if ((selectedTask.status === 'needs' && (openCl?.question || selectedTask.need)) || (openCl && (openCl.options?.length || openCl.fields?.length))) return { kind: 'decision', taskId: selectedTask.id, question: openCl?.question || selectedTask.need || selectedTask.title, ...(proj ? { project: proj } : {}) };
      return { kind: 'task', taskId: selectedTask.id, title: selectedTask.title, ...(proj ? { project: proj } : {}) };
    }
    if (route === 'project' && projectSlug) return { kind: 'project', slug: projectSlug, folder: activeProject?.path };
    return { kind: 'home' };
  });

  function reconcileScope(slug: string, serverPrompts: TimelinePrompt[]): void {
    const low = slug.toLowerCase(), opts = optimisticByScope[low]; if (!opts?.length) return;
    const nowTs = Date.now(), refreshedAt = timelineRefreshedAt[low] ?? 0;
    const kept = opts.filter((op) => {
      const m = serverPrompts.some((sp) => (op.client_msg_id && sp.client_msg_id === op.client_msg_id) || (normTxt(sp.text) === normTxt(op.text) && Math.abs(Number(sp.at || 0) - Number(op.at || 0)) < 300_000));
      if (m && op.client_msg_id) persistOutbox(outboxEntries.filter((e) => e.client_msg_id !== op.client_msg_id));
      return !m && (op._offlineQueued || refreshedAt < op.at || nowTs - op.at < 180_000);
    });
    if (kept.length !== opts.length) { const next = { ...optimisticByScope }; if (kept.length) next[low] = kept; else delete next[low]; optimisticByScope = next; }
  }
  async function refreshState(force = false): Promise<void> {
    if (authStatus === 'unauthenticated') return;
    const reqEpoch = stateMutationEpoch;
    try {
      const res = await fetchDashboardState(force);
      if (reqEpoch !== stateMutationEpoch) return;
      if (res.changed && res.state) {
        state = pendingArchivedSlugs.size > 0 ? { ...res.state, projects: res.state.projects.filter((p) => !pendingArchivedSlugs.has(p.slug.toLowerCase())) } : res.state;
        const d = res.state.developer_mode ?? res.state.dev_mode; if (typeof d === 'boolean') devMode = d;
        if (route === 'project' && selectedTaskId && !projectSlug) { const cur = state.tasks.find((x) => x.id === selectedTaskId); const cp = canonicalProjectSlug(cur?.project, state.projects); if (cp) projectSlug = cp; }
      }
      if (route === 'project' && projectSlug && !selectedTaskId && projectTab === 'prompts') {
        const low = projectSlug.toLowerCase();
        if (res.changed || (optimisticByScope[low]?.length ?? 0) > 0 || !timelineCache[low]) void loadTimeline(projectSlug, undefined, { dedupe: true });
      }
      error = ''; if (outboxEntries.length > 0) void flushOutbox();
    } catch (e) { if (e instanceof HttpError && (e.status === 401 || e.status === 403) && hiveNative.platform === 'web') { authStatus = 'unauthenticated'; authError = e.message; } else error = e instanceof Error ? e.message : 'Unable to reach Hive server.'; } finally { loading = false; }
  }
  const applyUrlDeepLink = (loc: Pick<Location, 'hash' | 'search' | 'pathname'> = window.location): void => {
    const h = loc.hash ?? '', tm = h.match(/(?:^#|&)task=(\d+)/), pm = h.match(/(?:^#|&)project=([^&]+)/);
    if (tm) openTask(Number(tm[1]), undefined, false);
    else if (pm?.[1]) { const sl = decodeURIComponent(pm[1]); openProject(sl, lastViewByProject[viewKey(sl)]?.tab ?? 'prompts', false); }
    else if (!h && route === 'project') { if (projectSlug) rememberProjectView(projectSlug, projectTab, selectedTaskId); route = 'home'; selectedTaskId = null; fallbackTask = null; focusedSubagent = null; refreshDrafts(); }
  };
  async function bootAuth(loc: Pick<Location, 'hash' | 'search' | 'pathname'> = window.location): Promise<boolean> {
    const hash = loc.hash ?? '', search = loc.search ?? '', km = hash.match(/(?:^#|&)key=([^&]+)/), urlKey = km?.[1] ? decodeURIComponent(km[1]) : (new URLSearchParams(search).get('key') ?? '');
    if (urlKey) {
      authStatus = 'checking'; authError = '';
      try { await loginWithKey(urlKey); const p = new URLSearchParams(search); p.delete('key'); const ch = hash.replace(/^#/, '').split('&').filter((s) => s && !s.startsWith('key=')).join('&'); window.history?.replaceState?.(null, '', `${loc.pathname}${p.toString() ? `?${p}` : ''}${ch ? `#${ch}` : ''}`); authStatus = 'authenticated'; applyUrlDeepLink({ ...loc, search: p.toString() ? `?${p}` : '', hash: ch ? `#${ch}` : '' }); await refreshState(true); void syncDevMode(); void refreshProviders(); return true; }
      catch (e) { authStatus = 'unauthenticated'; authError = e instanceof Error ? e.message : 'Invalid pairing key.'; return false; }
    }
    if (hiveNative.platform === 'web') { authStatus = 'checking'; authError = ''; try { await checkAuthMe(); } catch { try { await loginWithKey(''); } catch (e) { authStatus = 'unauthenticated'; authError = e instanceof Error ? e.message : 'Sign in with your Hive pairing key.'; return false; } } }
    authStatus = 'authenticated'; applyUrlDeepLink(loc); await refreshState(true); void syncDevMode(); void refreshProviders(); return true;
  }
  async function login(key: string): Promise<boolean> { authError = ''; try { await loginWithKey(key); resetStateEtag(); resetTimelineEtags(); authStatus = 'authenticated'; applyUrlDeepLink(); await refreshState(true); void syncDevMode(); void refreshProviders(); return true; } catch (e) { authError = e instanceof Error ? e.message : 'Invalid pairing key.'; return false; } }
  async function refreshProviders(force = false): Promise<void> {
    if (pollingProviders || (!force && runtimeCatalog.accounts.length > 0 && Object.keys(runtimeCatalog.models).length > 0)) return;
    pollingProviders = true;
    try { const cat = await fetchRuntimeCatalog(); if (cat.accounts.length || Object.keys(cat.models).length) { runtimeCatalog = cat; if (!runtimeSelection.provider) { const pick = cat.accounts.find((a) => a.default && a.signed_in !== false) ?? cat.accounts.find((a) => a.signed_in !== false) ?? cat.accounts[0]; if (pick?.id) { runtimeSelection = { ...runtimeSelection, provider: pick.id }; saveRuntimeSelection(runtimeSelection, storage); } } } } catch {} finally { pollingProviders = false; }
  }
  async function updateTaskRuntimeConfig(tid: number, patch: { provider?: string; model?: string; effort?: string }): Promise<void> {
    try { const res = await updateTaskConfig(tid, { ...patch, resume: false }); state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, ...(res.provider ? { provider: res.provider, agent_kind: res.provider } : patch.provider ? { provider: patch.provider, agent_kind: patch.provider } : {}), ...(res.model !== undefined ? { agent_model: res.model } : patch.model !== undefined ? { agent_model: patch.model } : {}), ...(res.effort !== undefined ? { agent_effort: res.effort } : patch.effort !== undefined ? { agent_effort: patch.effort } : {}) } : t)) }; void refreshState(true); } catch {}
  }
  function selectComposerProvider(id: string, tid?: number | null): void { const p = normalizeProviderId(id); if (!p) return; if (tid && tid > 0) { void updateTaskRuntimeConfig(tid, { provider: p }); return; } runtimeSelection = { provider: p, model: '', effort: p !== 'codex' && runtimeSelection.effort === 'ultra' ? 'max' : runtimeSelection.effort }; saveRuntimeSelection(runtimeSelection, storage); }
  function selectComposerModel(m: string, tid?: number | null): void { if (tid && tid > 0) { void updateTaskRuntimeConfig(tid, { model: m }); return; } const dm = runtimeCatalog.accounts.find((a) => a.id === runtimeSelection.provider)?.default_model ?? ''; runtimeSelection = { ...runtimeSelection, model: m === dm ? '' : m }; saveRuntimeSelection(runtimeSelection, storage); }
  function selectComposerEffort(e: string, tid?: number | null): void { if (tid && tid > 0) { void updateTaskRuntimeConfig(tid, { effort: e }); return; } const de = runtimeCatalog.accounts.find((a) => a.id === runtimeSelection.provider)?.default_effort ?? ''; runtimeSelection = { ...runtimeSelection, effort: e === de ? 'default' : e }; saveRuntimeSelection(runtimeSelection, storage); }
  async function syncDevMode(): Promise<void> { try { devMode = Boolean((await fetchDevMode()).developer_mode); if (devMode) void refreshProviders(); } catch {} }
  async function toggleDevMode(next: boolean): Promise<void> { devMode = next; try { devMode = Boolean((await apiSetDevMode(next)).developer_mode); if (devMode) void refreshProviders(); } catch { devMode = !next; } }
  async function loadOutcome(tid: number, force = false): Promise<TaskOutcome | null> {
    if (!force && outcomeCache[tid]) return outcomeCache[tid] ?? null;
    outcomeLoading = { ...outcomeLoading, [tid]: true };
    try { const d = await fetchTaskOutcome(tid); outcomeCache = { ...outcomeCache, [tid]: d }; if (route === 'project' && selectedTaskId === tid && !projectSlug && d.project) { const cp = canonicalProjectSlug(d.project, state.projects); if (cp) projectSlug = cp; } return d; } catch { return null; } finally { outcomeLoading = { ...outcomeLoading, [tid]: false }; }
  }
  async function runLatestTimelineFetch(slug: string, force: boolean): Promise<void> {
    const low = slug.toLowerCase(), startedAt = Date.now();
    if (force) resetTimelineEtags(slug);
    try {
      const r = await fetchTimeline(slug, undefined, 40, force);
      timelineRefreshedAt[low] = Math.max(timelineRefreshedAt[low] ?? 0, startedAt);
      if (r.changed === false) { reconcileScope(low, timelineCache[low] ?? []); return; }
      const inc = Array.isArray(r.prompts) ? r.prompts : [];
      timelineCache = { ...timelineCache, [low]: inc };
      reconcileScope(low, inc);
    } catch {}
  }
  async function loadTimeline(slug: string, beforeAt?: number, opts?: { force?: boolean; dedupe?: boolean }): Promise<void> {
    if (!slug) return;
    const low = slug.toLowerCase();
    if (beforeAt && beforeAt > 0) {
      try { const r = await fetchTimeline(slug, beforeAt), inc = Array.isArray(r.prompts) ? r.prompts : [], merged = [...inc, ...(timelineCache[low] ?? []).filter((p) => !inc.some((n) => n.id === p.id))]; timelineCache = { ...timelineCache, [low]: merged }; reconcileScope(low, merged); } catch {}
      return;
    }
    const startLatest = (force: boolean): Promise<void> => {
      const p = runLatestTimelineFetch(slug, force).finally(() => { if (timelineInFlight.get(low) === p) timelineInFlight.delete(low); });
      timelineInFlight.set(low, p); return p;
    };
    const force = Boolean(opts?.force), inflight = timelineInFlight.get(low);
    if (inflight) {
      if (opts?.dedupe && !force) return inflight;
      const pending = timelinePending.get(low);
      if (pending) { if (force) pending.force = true; return pending.promise; }
      const entry = { force, promise: Promise.resolve() };
      entry.promise = inflight.then(() => { timelinePending.delete(low); return startLatest(entry.force); });
      timelinePending.set(low, entry);
      return entry.promise;
    }
    return startLatest(force);
  }
  async function loadOlderDone(slug: string): Promise<HiveTask[]> {
    const oldest = projectTasks.filter(isTaskDone).reduce<HiveTask | null>((a, t) => (!a || Number(t.updated ?? t.at ?? 0) < Number(a.updated ?? a.at ?? 0) ? t : a), null), r = await fetchOlderDone(slug, oldest?.id, oldest?.updated);
    if (r.tasks?.length) { const seen = new Set(state.tasks.map((t) => t.id)), extras = r.tasks.filter((t) => !seen.has(t.id)); if (extras.length) state = { ...state, tasks: [...state.tasks, ...extras] }; }
    return r.tasks ?? [];
  }
  async function toggleTaskRead(tid: number, reviewed: boolean): Promise<void> {
    stateMutationEpoch += 1;
    const prev = state.tasks, ts = Date.now();
    state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, reviewed_at: reviewed ? Math.max(ts, taskDisplayTime(t) + 1, Number(t.updated ?? 0) + 1) : 0 } : t)) };
    try {
      const res = await markTaskReviewed(tid, reviewed);
      resetStateEtag();
      if (reviewed && typeof res?.reviewed_at === 'number' && res.reviewed_at > 0) {
        state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, reviewed_at: Math.max(res.reviewed_at!, taskDisplayTime(t)) } : t)) };
      }
    } catch { state = { ...state, tasks: prev }; }
  }
  async function markAllReadAction(slug?: string): Promise<void> { stateMutationEpoch += 1; const prev = state.tasks, low = slug?.toLowerCase() ?? '', ts = Date.now(); state = { ...state, tasks: state.tasks.map((t) => (isTaskDone(t) && (!low || canonicalProjectSlug(t.project, state.projects).toLowerCase() === low) ? { ...t, reviewed_at: Math.max(ts, taskDisplayTime(t) + 1, Number(t.updated ?? 0) + 1) } : t)) }; try { await markAllDoneRead(slug); resetStateEtag(); void refreshState(true); } catch { state = { ...state, tasks: prev }; } }
  async function parkTaskAction(tid: number): Promise<void> { stateMutationEpoch += 1; const prev = state.tasks; state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, status: 'idle', need: '', why: '' } : t)) }; try { await parkTask(tid); resetStateEtag(); void refreshState(true); } catch { state = { ...state, tasks: prev }; } }
  async function parkProjectAction(slug: string): Promise<void> {
    const low = canonicalProjectSlug(slug, state.projects).toLowerCase() || slug.toLowerCase();
    const targets = state.tasks.filter((t) => t && canonicalProjectSlug(t.project, state.projects).toLowerCase() === low && t.assignee !== 'owner' && (!t.is_system_service || t.status === 'needs') && !isTaskDone(t) && t.status !== 'dropped' && t.status !== 'idle' && t.status !== 'paused');
    if (!targets.length) return;
    const ids = new Set(targets.map((t) => t.id)), prevById = new Map(targets.map((t) => [t.id, t]));
    stateMutationEpoch += 1;
    state = { ...state, tasks: state.tasks.map((t) => (ids.has(t.id) ? { ...t, status: 'idle', need: '', why: '' } : t)) };
    const results = await Promise.allSettled(targets.map((t) => parkTask(t.id)));
    const failed = new Set(targets.filter((_, i) => results[i]?.status === 'rejected').map((t) => t.id));
    if (failed.size > 0) state = { ...state, tasks: state.tasks.map((t) => (failed.has(t.id) ? (prevById.get(t.id) ?? t) : t)) };
    resetStateEtag(); void refreshState(true);
  }
  async function resumeProjectAction(slug: string): Promise<void> {
    const low = canonicalProjectSlug(slug, state.projects).toLowerCase() || slug.toLowerCase();
    const targets = visibleTasks.filter((t) => canonicalProjectSlug(t.project, state.projects).toLowerCase() === low && (t.status === 'idle' || t.status === 'paused'));
    if (!targets.length) return;
    const ids = new Set(targets.map((t) => t.id)), prevById = new Map(targets.map((t) => [t.id, t]));
    stateMutationEpoch += 1;
    state = { ...state, tasks: state.tasks.map((t) => (ids.has(t.id) ? { ...t, status: 'open' } : t)) };
    const results = await Promise.allSettled(targets.map((t) => resumeTask(t.id)));
    const failed = new Set(targets.filter((_, i) => results[i]?.status === 'rejected').map((t) => t.id));
    if (failed.size > 0) state = { ...state, tasks: state.tasks.map((t) => (failed.has(t.id) ? (prevById.get(t.id) ?? t) : t)) };
    resetStateEtag(); void refreshState(true);
  }
  const pendingNeedsRollback = new Map<number, { prevTask?: HiveTask; prevOutcome?: TaskOutcome }>();
  function clearTaskNeedsOptimistic(tid: number): void {
    stateMutationEpoch += 1;
    const prevTask = state.tasks.find((t) => t.id === tid), prevOutcome = outcomeCache[tid];
    pendingNeedsRollback.set(tid, { prevTask, prevOutcome });
    if (prevTask) state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, status: t.status === 'needs' ? 'working' : t.status, need: '', why: '', needs_kind: '', needs_is_error: false, clarify: null, follow_up: null } : t)) };
    if (prevOutcome) outcomeCache = { ...outcomeCache, [tid]: { ...prevOutcome, status: prevOutcome.status === 'needs' ? 'working' : prevOutcome.status, need: '', why: '', clarify: null, follow_up: null } };
  }
  function rollbackTaskNeedsOptimistic(tid: number): void {
    const snap = pendingNeedsRollback.get(tid); if (!snap) return;
    pendingNeedsRollback.delete(tid); stateMutationEpoch += 1;
    if (snap.prevTask) state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? snap.prevTask! : t)) };
    if (snap.prevOutcome) outcomeCache = { ...outcomeCache, [tid]: snap.prevOutcome };
  }
  function commitTaskNeedsOptimistic(tid: number): void { pendingNeedsRollback.delete(tid); }
  const resumeTaskAction = async (tid: number): Promise<void> => { stateMutationEpoch += 1; await resumeTask(tid); resetStateEtag(); void refreshState(true); }, endTaskAction = async (tid: number): Promise<void> => { stateMutationEpoch += 1; await endTask(tid); resetStateEtag(); void refreshState(true); };
  const transferSessionAction = async (tid: number, targetNode: string): Promise<void> => { stateMutationEpoch += 1; if (targetNode === 'hive' || targetNode === 'external') { const res = await transferSessionRunner(tid, targetNode); if (targetNode === 'external' && res?.cli_command && typeof navigator !== 'undefined' && navigator.clipboard?.writeText) void navigator.clipboard.writeText(res.cli_command).catch(() => {}); } else { await transferSession(tid, targetNode); } resetStateEtag(); void refreshState(true); }, assignFolderAction = async (tid: number, folder: string): Promise<void> => { stateMutationEpoch += 1; await assignFolder(tid, folder); resetStateEtag(); void refreshState(true); }, pinTaskAction = async (tid: number, pinned: boolean): Promise<void> => { stateMutationEpoch += 1; await pinTask(tid, pinned); resetStateEtag(); void refreshState(true); };
  async function archiveProjectAction(slug: string): Promise<void> {
    stateMutationEpoch += 1;
    const prev = state.projects, low = slug.toLowerCase();
    pendingArchivedSlugs.add(low);
    delete lastViewByProject[low];
    state = { ...state, projects: state.projects.filter((p) => p.slug.toLowerCase() !== low) };
    if (route === 'project' && projectSlug.toLowerCase() === low) { route = 'home'; projectSlug = ''; selectedTaskId = null; fallbackTask = null; focusedSubagent = null; syncBrowserHash(); }
    try { await archiveProject(slug); resetStateEtag(); await refreshState(true); }
    catch { state = { ...state, projects: prev }; }
    finally { pendingArchivedSlugs.delete(low); }
  }
  async function retireSessionAction(tid: number): Promise<void> { stateMutationEpoch += 1; const prev = state.tasks; for (const k of Object.keys(lastViewByProject)) { if (lastViewByProject[k]?.taskId === tid) lastViewByProject[k] = { tab: lastViewByProject[k]!.tab, taskId: null }; } state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, status: 'dropped' } : t)) }; if (selectedTaskId === tid) { selectedTaskId = null; fallbackTask = null; focusedSubagent = null; route = 'home'; syncBrowserHash(); } try { await retireSession(tid); resetStateEtag(); void refreshState(true); } catch { state = { ...state, tasks: prev }; } }
  async function respondApprovalAction(id: string, decision: 'approve' | 'comment' | 'ignore', comment = ''): Promise<void> { stateMutationEpoch += 1; const prevAps = state.approvals, prevTasks = state.tasks, ap = prevAps.find((a) => a.id === id); state = { ...state, approvals: prevAps.filter((a) => a.id !== id), tasks: ap?.task_id ? prevTasks.map((t) => (t.id === ap.task_id ? { ...t, has_pending_approval: false, status: t.status === 'needs' ? 'working' : t.status } : t)) : prevTasks }; try { await respondApproval(id, decision, comment); resetStateEtag(); void refreshState(true); } catch (e) { state = { ...state, approvals: prevAps, tasks: prevTasks }; throw e; } }
  function openProject(slug: string, tab?: ProjectTab, syncUrl = true): void {
    const k = viewKey(slug);
    if (route === 'project' && projectSlug && viewKey(projectSlug) !== k) rememberProjectView(projectSlug, projectTab, selectedTaskId);
    const saved = k ? lastViewByProject[k] : undefined;
    let nextTab: ProjectTab = tab ?? saved?.tab ?? 'prompts';
    let nextTaskId: number | null = null;
    if (tab === undefined) {
      const clickingActiveTaskProject = route === 'project' && viewKey(projectSlug) === k && selectedTaskId !== null;
      if (clickingActiveTaskProject) {
        nextTab = saved?.tab ?? projectTab;
        nextTaskId = null;
      } else if (saved?.taskId != null) {
        const valid = state.tasks.find((x) => x.id === saved.taskId && x.status !== 'dropped' && canonicalProjectSlug(x.project, state.projects).toLowerCase() === k);
        if (valid) nextTaskId = valid.id;
      }
    }
    route = 'project'; projectSlug = slug; projectTab = nextTab; selectedTaskId = nextTaskId; fallbackTask = null; focusedSubagent = null; settingsFocus = '';
    rememberProjectView(slug, nextTab, nextTaskId);
    if (syncUrl) syncBrowserHash('push');
    refreshDrafts();
    if (nextTaskId != null) void loadOutcome(nextTaskId);
    else if (nextTab === 'prompts') void loadTimeline(slug);
  }
  function closeTaskDetail(): void {
    const curTask = selectedTask ?? (selectedTaskId ? (state.tasks.find((t) => t.id === selectedTaskId) ?? outcomeCache[selectedTaskId] ?? fallbackTask) : null);
    const resolved = canonicalProjectSlug(projectSlug || curTask?.project, state.projects);
    if (resolved) {
      const k = viewKey(resolved), savedTab = lastViewByProject[k]?.tab ?? projectTab ?? 'prompts';
      route = 'project'; projectSlug = resolved; projectTab = savedTab; selectedTaskId = null; fallbackTask = null; focusedSubagent = null;
      rememberProjectView(resolved, savedTab, null);
      syncBrowserHash('replace'); refreshDrafts();
      if (savedTab === 'prompts') void loadTimeline(resolved, undefined, { dedupe: true });
      return;
    }
    selectedTaskId = null; fallbackTask = null; focusedSubagent = null; route = 'home'; syncBrowserHash('replace'); refreshDrafts();
  }
  function openTask(tid: number, hint?: Partial<HiveTask>, syncUrl = true): void {
    const t = state.tasks.find((x) => x.id === tid), cached = outcomeCache[tid], rawProj = t?.project ?? cached?.project ?? hint?.project ?? '', proj = canonicalProjectSlug(rawProj, state.projects);
    const prevKey = viewKey(projectSlug), nextKey = viewKey(proj), sameProj = Boolean(prevKey && nextKey && prevKey === nextKey);
    if (route === 'project' && projectSlug && !sameProj) rememberProjectView(projectSlug, projectTab, selectedTaskId);
    const nextTab: ProjectTab = sameProj ? projectTab : (nextKey ? (lastViewByProject[nextKey]?.tab ?? 'prompts') : 'prompts');
    route = 'project'; projectSlug = proj; projectTab = nextTab;
    fallbackTask = t ? null : { id: tid, title: hint?.title ?? `Task #${tid}`, project: proj, status: hint?.status ?? 'done', updated: hint?.updated ?? hint?.at };
    selectedTaskId = tid; focusedSubagent = null; settingsFocus = '';
    if (proj) rememberProjectView(proj, nextTab, tid);
    if (syncUrl) syncBrowserHash('push'); refreshDrafts(); void loadOutcome(tid, true);
    if (t && isTaskDone(t) && isTaskUnread(t)) void toggleTaskRead(tid, true);
  }
  function openSettings(tab: SettingsTab | 'design' = 'general', focus = ''): void {
    if (route === 'project' && projectSlug) rememberProjectView(projectSlug, projectTab, selectedTaskId);
    route = 'settings'; selectedTaskId = null; fallbackTask = null; focusedSubagent = null;
    const norm = String(tab || 'general').trim().toLowerCase();
    if (norm === 'design') { settingsTab = 'rules'; settingsFocus = focus || 'design'; settingsFocusSeq += 1; }
    else { settingsTab = norm as SettingsTab; settingsFocus = focus; if (focus) settingsFocusSeq += 1; }
    syncBrowserHash(); refreshDrafts();
  }
  function findSubagentById(subId: string): { id: string; name: string; task_id?: number; project?: string } | null {
    const raw = String(subId || '').trim(); if (!raw) return null;
    const low = raw.toLowerCase(), stripped = low.replace(/^task[:-]/i, ''), numId = /^\d+$/.test(stripped) ? Number(stripped) : 0;
    const sub = state.subagents.find((s) => s && (String(s.id || '').toLowerCase() === low || (numId > 0 && (Number(s.task_id) === numId || String(s.id || '').toLowerCase() === stripped || String(s.id || '').toLowerCase() === `task-${numId}`))));
    if (sub) { const lk = (sub.task_id ? state.tasks.find((t) => t.id === sub.task_id) : null) ?? (sub.parent_task_id ? state.tasks.find((t) => t.id === sub.parent_task_id) : null); const pr = sub.project || lk?.project; return { id: sub.id, name: cleanLabel(sub.name || sub.title || lk?.title || 'Subagent') || 'Subagent', task_id: sub.task_id || (numId > 0 ? numId : undefined), project: pr ? canonicalProjectSlug(pr, state.projects) : undefined }; }
    const hit = numId > 0 ? (state.tasks.find((t) => t && t.is_subagent && (t.id === numId || Number(t.agent_id) === numId)) ?? state.tasks.find((t) => t && (t.id === numId || Number(t.agent_id) === numId))) : state.tasks.find((t) => t && t.is_subagent && String(t.agent_name || '').toLowerCase() === low);
    return hit ? { id: raw, name: cleanLabel(hit.agent_name || hit.title || 'Subagent') || 'Subagent', task_id: hit.id, project: hit.project ? canonicalProjectSlug(hit.project, state.projects) : undefined } : null;
  }
  function queueQuote(quote: InlineQuotePayload): void { pendingQuote = { seq: ++qSeq, quote }; }
  async function flushOutbox(): Promise<number> {
    if (flushingOutbox || !outboxEntries.length) return flushingOutbox ?? 0;
    flushingOutbox = (async () => {
      let sent = 0;
      for (const e of [...outboxEntries]) {
        try { if (e.kind === 'message' && e.taskId) await sendTaskMessage(e.taskId, e.payload as unknown as Parameters<typeof sendTaskMessage>[1]); else await createSession(e.payload as unknown as Parameters<typeof createSession>[0]); persistOutbox(outboxEntries.filter((x) => x.id !== e.id)); const sc = e.scopeKey ? optimisticByScope[e.scopeKey] : undefined; if (e.scopeKey && sc) optimisticByScope = { ...optimisticByScope, [e.scopeKey]: sc.map((p) => (p.client_msg_id === e.client_msg_id ? { ...p, _offlineQueued: false, _outboxError: '' } : p)) }; if (e.projectSlug) { resetTimelineEtags(e.projectSlug); void loadTimeline(e.projectSlug, undefined, { force: true }); } sent++; }
        catch (err) { const msg = err instanceof Error ? err.message : 'Send failed'; if (!isTransientOutboxError(err)) { persistOutbox(outboxEntries.filter((x) => x.id !== e.id)); continue; } persistOutbox(outboxEntries.map((x) => (x.id === e.id ? { ...x, attempts: x.attempts + 1, lastError: msg } : x))); break; }
      }
      if (sent > 0) void refreshState(true); return sent;
    })().finally(() => { flushingOutbox = null; });
    return flushingOutbox;
  }
  function discardOutboxEntry(id: string): void { const hit = outboxEntries.find((e) => e.id === id); persistOutbox(outboxEntries.filter((e) => e.id !== id)); if (hit?.scopeKey) { const next = (optimisticByScope[hit.scopeKey] ?? []).filter((p) => p.client_msg_id !== hit.client_msg_id), copy = { ...optimisticByScope }; if (next.length) copy[hit.scopeKey] = next; else delete copy[hit.scopeKey]; optimisticByScope = copy; } }
  async function handleComposerSubmit(p: ComposerSubmitPayload, opts: { queue?: boolean } = {}): Promise<void> {
    const precomposed = (p as ComposerSubmitPayload & { composedText?: string }).composedText?.trim() ?? '';
    const refs: string[] = [], attachmentIds: string[] = [];
    let composed = '';
    if (precomposed) {
      let bodyText = precomposed;
      for (let i = 0; i < p.attachments.length; i += 1) {
        const token = `Attachment: __hive_att_${i}__`;
        let replacement = '';
        try {
          const u = await uploadAttachment(p.attachments[i]!);
          if (u.id) attachmentIds.push(u.id);
          const ref = u.url || u.path;
          if (ref) replacement = `Attachment: ${ref}`;
        } catch {}
        if (bodyText.includes(token)) bodyText = replacement ? bodyText.replace(token, replacement) : bodyText.replace(token, '').replace(/[ \t]+\n/g, '\n').replace(/^[ \t]+$/gm, '');
        else if (replacement && !bodyText.includes(replacement.slice('Attachment: '.length))) refs.push(replacement);
      }
      composed = [bodyText.replace(/\n{3,}/g, '\n\n').trim(), ...refs].filter(Boolean).join('\n\n').trim();
    } else {
      for (const q of p.inlineQuotes) { if (q.kind === 'local-file' || q.localPathRef) refs.push(formatLocalPathRef(q)); else if (q.kind === 'image' && q.src && !q.src.startsWith('blob:')) refs.push(`Attachment: ${q.src}`); else if (q.kind === 'file-line' && q.path) refs.push(q.path.startsWith('/api/files/') ? `Attachment: ${q.path}` : `> ${q.path}${q.line ? `:${q.line}` : ''}${q.text ? ` — ${q.text}` : ''}`); else if (q.kind === 'text' && q.text) refs.push(q.text.split(/\r?\n/).map((l) => `> ${l}`).join('\n')); else if (q.kind === 'element' && q.selector) refs.push(`> Element: \`${q.selector}\``); }
      for (const f of p.attachments) try { const u = await uploadAttachment(f); if (u.id) attachmentIds.push(u.id); if (u.url || u.path) refs.push(`Attachment: ${u.url || u.path}`); } catch {}
      composed = [...refs, p.text].filter(Boolean).join('\n\n').trim();
    }
    const dec = p.inlineQuotes.find((q) => q.kind === 'decision');
    if (!composed && !dec) return;
    const cid = makeMsgId(), queue = Boolean(opts.queue), targetTaskId = (p.target.kind === 'task' || p.target.kind === 'decision') ? p.target.taskId : null;
    const targetTask = targetTaskId ? (state.tasks.find((t) => t.id === targetTaskId) ?? (selectedTask?.id === targetTaskId ? selectedTask : null)) : null;
    const scopeSlug = p.target.kind === 'project' ? p.target.slug : targetTask ? canonicalProjectSlug(targetTask.project, state.projects) : (selectedTask?.project || projectSlug || ''), scopeKey = scopeSlug.toLowerCase();
    const optPrompt: TimelinePrompt = { id: `opt:${cid}`, client_msg_id: cid, at: Date.now(), text: composed || dec?.label || '', who: 'owner', tasks: [], _optimistic: true };
    if (scopeKey) optimisticByScope = { ...optimisticByScope, [scopeKey]: [...(optimisticByScope[scopeKey] ?? []), optPrompt] };
    let draft: OutboxEntry | null = null;
    const rt = { ...(p.provider ? { provider: p.provider } : {}), ...(p.model ? { model: p.model } : {}), ...(p.effort ? { effort: p.effort } : {}) };
    try {
      if (dec?.taskId) { clearTaskNeedsOptimistic(dec.taskId); try { await submitTaskClarify(dec.taskId, composed || dec.label, dec.text || dec.label, cid); commitTaskNeedsOptimistic(dec.taskId); void loadOutcome(dec.taskId, true); } catch (e) { rollbackTaskNeedsOptimistic(dec.taskId); throw e; } }
      else if (p.target.kind === 'decision' && !hasOpenClarifyCard(targetTask ?? selectedTask, outcomeCache[p.target.taskId] ?? null)) { clearTaskNeedsOptimistic(p.target.taskId); try { await submitTaskClarify(p.target.taskId, composed, undefined, cid); commitTaskNeedsOptimistic(p.target.taskId); void loadOutcome(p.target.taskId, true); } catch (e) { rollbackTaskNeedsOptimistic(p.target.taskId); throw e; } }
      else if (p.target.kind === 'decision' || p.target.kind === 'task') { const body = { text: composed, follows_up_task_id: p.inlineQuotes.find((q) => q.kind === 'task')?.taskId ?? p.target.taskId, target_task_id: p.target.taskId, queue, client_msg_id: cid, ...(attachmentIds.length ? { attachment_ids: attachmentIds } : {}), ...rt }; draft = { id: cid, client_msg_id: cid, scopeKey, projectSlug: scopeSlug, kind: 'message', taskId: p.target.taskId, payload: body, text: composed, at: optPrompt.at, attempts: 0 }; await sendTaskMessage(p.target.taskId, body); void loadOutcome(p.target.taskId, true); }
      else if (p.target.kind === 'subagent') { const n = Number(p.target.subagentId.replace(/^task-/, '')); if (n > 0) { const body = { text: composed, target_task_id: n, queue, client_msg_id: cid, ...(attachmentIds.length ? { attachment_ids: attachmentIds } : {}) }; draft = { id: cid, client_msg_id: cid, scopeKey, projectSlug: scopeSlug, kind: 'message', taskId: n, payload: body, text: composed, at: optPrompt.at, attempts: 0 }; await sendTaskMessage(n, body); } }
      else if (p.target.kind === 'project') { const tgtCanon = canonicalProjectSlug(p.target.slug, state.projects).toLowerCase(), tgtTasks = visibleTasks.filter((t) => canonicalProjectSlug(t.project, state.projects).toLowerCase() === tgtCanon), rep = tgtTasks.find((t) => t.status === 'working' || t.status === 'open') ?? tgtTasks[0]; if (rep) { const body = { text: composed, target_task_id: rep.id, queue, client_msg_id: cid, ...(attachmentIds.length ? { attachment_ids: attachmentIds } : {}), ...rt }; draft = { id: cid, client_msg_id: cid, scopeKey, projectSlug: p.target.slug, kind: 'message', taskId: rep.id, payload: body, text: composed, at: optPrompt.at, attempts: 0 }; await sendTaskMessage(rep.id, body); } else { const body = { text: composed, project: p.target.slug, client_msg_id: cid, ...(attachmentIds.length ? { attachment_ids: attachmentIds } : {}), ...rt }; draft = { id: cid, client_msg_id: cid, scopeKey, projectSlug: p.target.slug, kind: 'session', payload: body, text: composed, at: optPrompt.at, attempts: 0 }; await createSession(body); } }
      else { const body = { text: composed, client_msg_id: cid, ...(attachmentIds.length ? { attachment_ids: attachmentIds } : {}), ...rt }; draft = { id: cid, client_msg_id: cid, scopeKey: '__home__', kind: 'session', payload: body, text: composed, at: optPrompt.at, attempts: 0 }; await createSession(body); }
      if (scopeSlug) { resetTimelineEtags(scopeSlug); void loadTimeline(scopeSlug, undefined, { force: true }); }
      void refreshState(true);
    } catch (err) {
      if (draft && isTransientOutboxError(err)) { const msg = err instanceof Error ? err.message : 'Queued offline', queued: OutboxEntry = { ...draft, attempts: 1, lastError: msg }; persistOutbox([...outboxEntries.filter((e) => e.client_msg_id !== cid), queued]); if (scopeKey) optimisticByScope = { ...optimisticByScope, [scopeKey]: (optimisticByScope[scopeKey] ?? []).map((op) => (op.client_msg_id === cid ? { ...op, _offlineQueued: true, _outboxId: queued.id, _outboxError: msg } : op)) }; return; }
      if (scopeKey) { const rest = (optimisticByScope[scopeKey] ?? []).filter((op) => op.client_msg_id !== cid), copy = { ...optimisticByScope }; if (rest.length) copy[scopeKey] = rest; else delete copy[scopeKey]; optimisticByScope = copy; }
      error = err instanceof Error ? err.message : 'Unable to send prompt.';
    } finally { queueMicrotask(refreshDrafts); }
  }
  return {
    get state() { return state; }, setStateForTest(next: HiveState) { state = next; loading = false; authStatus = 'authenticated'; const d = next.developer_mode ?? next.dev_mode; if (typeof d === 'boolean') devMode = d; refreshDrafts(); },
    get authStatus() { return authStatus; }, set authStatus(v: AuthStatus) { authStatus = v; }, get authError() { return authError; },
    get route() { return route; }, set route(v: MainRoute) { if (v !== 'project' && route === 'project' && projectSlug) rememberProjectView(projectSlug, projectTab, selectedTaskId); route = v; if (v !== 'project') { selectedTaskId = null; fallbackTask = null; focusedSubagent = null; } if (v !== 'settings') settingsFocus = ''; syncBrowserHash(); refreshDrafts(); },
    get projectSlug() { return projectSlug; }, get projectTab() { return projectTab; }, set projectTab(v: ProjectTab) { projectTab = v; selectedTaskId = null; fallbackTask = null; focusedSubagent = null; if (projectSlug) rememberProjectView(projectSlug, v, null); syncBrowserHash(); if (v === 'prompts' && route === 'project' && projectSlug) void loadTimeline(projectSlug, undefined, { dedupe: true }); },
    get selectedTaskId() { return selectedTaskId; }, set selectedTaskId(v: number | null) { selectedTaskId = v; if (v == null) { fallbackTask = null; focusedSubagent = null; } if (route === 'project' && projectSlug) rememberProjectView(projectSlug, projectTab, v); syncBrowserHash(); if (v == null && route === 'project' && projectSlug && projectTab === 'prompts') void loadTimeline(projectSlug, undefined, { dedupe: true }); },
    get settingsTab() { return settingsTab; }, set settingsTab(v: SettingsTab) { settingsTab = v; }, get settingsFocus() { return settingsFocus; }, get settingsFocusSeq() { return settingsFocusSeq; },
    get devMode() { return devMode; }, set devMode(v: boolean) { devMode = v; }, get loading() { return loading; }, get error() { return error; },
    get now() { return now; }, tickNow() { now = Date.now(); },
    get contextMenu() { return contextMenu; }, set contextMenu(v: TaskContextMenuState | null) { contextMenu = v; },
    get lightbox() { return lightbox; }, set lightbox(v: { src: string; alt: string } | null) { lightbox = v; },
    get focusedSubagent() { return focusedSubagent; }, set focusedSubagent(v: { id: string; name: string } | null) { focusedSubagent = v; },
    get pendingQuote() { return pendingQuote; }, get projects() { return projects; }, get visibleTasks() { return visibleTasks; },
    get approvals(): HiveApproval[] { return state.approvals; }, get vmConnected() { return vmConnected; }, get standaloneSessions() { return standaloneSessions; },
    get projectWaitingBySlug() { return projectWaitingBySlug; }, get homeWaitingCount() { return homeWaitingCount; }, get outboxEntries() { return outboxEntries; },
    get draftTaskIds(): ReadonlySet<number> { return draftSnapshot.taskIds; }, get projectDraftSlugs() { return projectDraftSlugs; }, get activeTabDrafts() { return activeTabDrafts; },
    get activeProject() { return activeProject; }, get projectTasks() { return projectTasks; }, get selectedTask() { return selectedTask; },
    get taskStepper() { return taskStepper; }, get composerTarget() { return composerTarget; }, get canQueueComposer() { return canQueueComposer; },
    get runtimeCatalog() { return runtimeCatalog; }, get runtimeSelection() { return runtimeSelection; }, setRuntimeCatalogForTest(cat: ComposerRuntimeCatalog) { runtimeCatalog = cat; },
    refreshDrafts,
    getOutcome: (tid: number): TaskOutcome | null => outcomeCache[tid] ?? null,
    isOutcomeLoading: (tid: number): boolean => Boolean(outcomeLoading[tid]),
    getTimeline: (slug: string): TimelinePrompt[] => { const low = slug.toLowerCase(), srv = timelineCache[low] ?? [], opts = optimisticByScope[low] ?? []; return opts.length ? [...srv, ...opts] : srv; },
    subagentsForProject: (slug: string): HiveSubagent[] => {
      if (!slug) return state.subagents;
      const canonSlug = canonicalProjectSlug(slug, state.projects).toLowerCase();
      if (!canonSlug) return [];
      const pIds = new Set(state.tasks.filter((t) => canonicalProjectSlug(t.project, state.projects).toLowerCase() === canonSlug).map((t) => t.id));
      return state.subagents.filter((s) => {
        if (!s) return false;
        const subCanon = canonicalProjectSlug(s.project, state.projects).toLowerCase();
        return Boolean((subCanon && subCanon === canonSlug) || (s.task_id && pIds.has(s.task_id)) || (s.parent_task_id && pIds.has(s.parent_task_id)));
      });
    },
    getTaskStepper, stepTask, bootAuth, applyUrlDeepLink, login, refreshState, refreshProviders, selectComposerProvider, selectComposerModel, selectComposerEffort, updateTaskRuntimeConfig, syncDevMode, toggleDevMode, loadOutcome, loadTimeline, loadOlderDone, toggleTaskRead, markAllReadAction, parkTaskAction, parkProjectAction, resumeProjectAction, clearTaskNeedsOptimistic, rollbackTaskNeedsOptimistic, commitTaskNeedsOptimistic, resumeTaskAction, endTaskAction, transferSessionAction, assignFolderAction, archiveProjectAction, retireSessionAction, pinTaskAction, respondApprovalAction, openProject, closeTaskDetail, openTask, openSettings, findSubagentById, queueQuote, handleComposerSubmit, flushOutbox, discardOutboxEntry, projectLabelFor,
  };
}
export const hiveStore = createHiveStore();
