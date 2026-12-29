import { createSession, fetchDashboardState, fetchDevMode, fetchProjectTimeline, fetchTaskOutcome, markTaskReviewed, sendTaskMessage, setDevMode as apiSetDevMode, submitTaskClarify, uploadAttachment } from '../api/client.js';
import type { ComposerSubmitPayload, ComposerTarget, InlineQuotePayload } from '../types/composer.js';
import type { HiveProject, HiveState, HiveSubagent, HiveTask, MainRoute, ProjectTab, SettingsTab, TaskContextMenuState, TaskOutcome, TimelinePrompt } from '../types/hive.js';
import { formatLocalPathRef } from '../utils/inline-quotes.js';
import { isTaskDone, isTaskUnread } from '../utils/format.js';

export function createHiveStore() {
  let state = $state<HiveState>({ projects: [], tasks: [], subagents: [], approvals: [] });
  let route = $state<MainRoute>('home'), projectSlug = $state(''), projectTab = $state<ProjectTab>('prompts');
  let selectedTaskId = $state<number | null>(null), fallbackTask = $state<HiveTask | null>(null), settingsTab = $state<SettingsTab>('general'), settingsFocus = $state('');
  let devMode = $state(false), loading = $state(true), error = $state(''), now = $state(Date.now());
  let contextMenu = $state<TaskContextMenuState | null>(null), lightbox = $state<{ src: string; alt: string } | null>(null);
  let focusedSubagent = $state<{ id: string; name: string } | null>(null);
  let outcomeCache = $state<Record<number, TaskOutcome>>({}), outcomeLoading = $state<Record<number, boolean>>({});
  let timelineCache = $state<Record<string, TimelinePrompt[]>>({});
  let qSeq = 0, pendingQuote = $state<{ seq: number; quote: InlineQuotePayload } | null>(null);

  const visibleTasks = $derived(state.tasks.filter((t) => t && t.status !== 'dropped' && t.assignee !== 'owner' && !t.is_subagent && (!t.is_system_service || t.status === 'needs')));
  const projects = $derived<HiveProject[]>(state.projects.filter((p) => p && String(p.status ?? '').toLowerCase() !== 'archived' && p.slug));
  const activeProject = $derived(projects.find((p) => p.slug.toLowerCase() === projectSlug.toLowerCase()) ?? null);
  const projectTasks = $derived(projectSlug ? visibleTasks.filter((t) => String(t.project ?? '').toLowerCase() === projectSlug.toLowerCase()) : []);
  const selectedTask = $derived.by<HiveTask | null>(() => { if (!selectedTaskId) return null; const hit = state.tasks.find((t) => t.id === selectedTaskId); if (hit) return hit; const out = outcomeCache[selectedTaskId]; return out ? { ...out, project: out.project ?? fallbackTask?.project } : (fallbackTask?.id === selectedTaskId ? fallbackTask : null); });
  const composerTarget = $derived.by<ComposerTarget>(() => {
    if (focusedSubagent) return { kind: 'subagent', subagentId: focusedSubagent.id, name: focusedSubagent.name };
    if (selectedTask) {
      const out = outcomeCache[selectedTask.id];
      if (selectedTask.status === 'needs' && (out?.clarify?.question || selectedTask.need)) return { kind: 'decision', taskId: selectedTask.id, question: out?.clarify?.question || selectedTask.need || selectedTask.title };
      return { kind: 'task', taskId: selectedTask.id, title: selectedTask.title };
    }
    if (route === 'project' && projectSlug) return { kind: 'project', slug: projectSlug, folder: activeProject?.path };
    return { kind: 'home' };
  });

  async function refreshState(force = false): Promise<void> {
    try {
      const res = await fetchDashboardState(force);
      if (res.changed && res.state) { state = res.state; if (typeof res.state.dev_mode === 'boolean') devMode = res.state.dev_mode; }
      error = '';
    } catch (e) { error = e instanceof Error ? e.message : 'Unable to reach Hive server.'; } finally { loading = false; }
  }
  async function syncDevMode(): Promise<void> { try { devMode = Boolean((await fetchDevMode()).enabled); } catch {} }
  async function toggleDevMode(next: boolean): Promise<void> { devMode = next; try { devMode = Boolean((await apiSetDevMode(next)).enabled); } catch { devMode = !next; } }
  async function loadOutcome(tid: number, force = false): Promise<TaskOutcome | null> {
    if (!force && outcomeCache[tid]) return outcomeCache[tid] ?? null;
    outcomeLoading = { ...outcomeLoading, [tid]: true };
    try { const d = await fetchTaskOutcome(tid); outcomeCache = { ...outcomeCache, [tid]: d }; return d; } catch { return null; } finally { outcomeLoading = { ...outcomeLoading, [tid]: false }; }
  }
  async function loadTimeline(slug: string): Promise<void> {
    if (!slug) return;
    try { const r = await fetchProjectTimeline(slug); timelineCache = { ...timelineCache, [slug.toLowerCase()]: Array.isArray(r.prompts) ? r.prompts : [] }; } catch {}
  }
  async function toggleTaskRead(tid: number, reviewed: boolean): Promise<void> {
    const prev = state.tasks;
    state = { ...state, tasks: state.tasks.map((t) => (t.id === tid ? { ...t, reviewed_at: reviewed ? Date.now() : 0 } : t)) };
    try { await markTaskReviewed(tid, reviewed); } catch { state = { ...state, tasks: prev }; }
  }
  function openProject(slug: string, tab: ProjectTab = 'prompts'): void { route = 'project'; projectSlug = slug; projectTab = tab; selectedTaskId = null; focusedSubagent = null; void loadTimeline(slug); }
  function openTask(tid: number, hint?: Partial<HiveTask>): void {
    const t = state.tasks.find((x) => x.id === tid), proj = t?.project ?? hint?.project ?? ''; route = 'project'; if (proj) projectSlug = proj;
    fallbackTask = t ? null : { id: tid, title: hint?.title ?? `Task #${tid}`, project: proj, status: hint?.status ?? 'done', updated: hint?.updated ?? hint?.at };
    selectedTaskId = tid; focusedSubagent = null; void loadOutcome(tid, true);
    if (t && isTaskDone(t) && isTaskUnread(t)) void toggleTaskRead(tid, true);
  }
  function openSettings(tab: SettingsTab = 'general', focus = ''): void { route = 'settings'; selectedTaskId = null; focusedSubagent = null; settingsTab = tab; settingsFocus = focus; }
  function queueQuote(quote: InlineQuotePayload): void { pendingQuote = { seq: ++qSeq, quote }; }
  async function handleComposerSubmit(p: ComposerSubmitPayload): Promise<void> {
    const refs: string[] = [];
    for (const q of p.inlineQuotes) {
      if (q.kind === 'local-file' || q.localPathRef) refs.push(formatLocalPathRef(q));
      else if (q.kind === 'file-line' && q.path) refs.push(`> ${q.path}${q.line ? `:${q.line}` : ''}${q.text ? ` — ${q.text}` : ''}`);
      else if (q.kind === 'text' && q.text) refs.push(`> ${q.text}`);
      else if (q.kind === 'element' && q.selector) refs.push(`> Element: \`${q.selector}\``);
    }
    for (const f of p.attachments) try { const u = await uploadAttachment(f); if (u.url || u.path) refs.push(`Attachment: ${u.url || u.path}`); } catch {}
    const composed = [...refs, p.text].filter(Boolean).join('\n\n').trim(), dec = p.inlineQuotes.find((q) => q.kind === 'decision');
    if (!composed && !dec) return;
    if (dec?.taskId) await submitTaskClarify(dec.taskId, composed || dec.label, dec.text || dec.label);
    else if (p.target.kind === 'decision') await submitTaskClarify(p.target.taskId, composed);
    else if (p.target.kind === 'task') await sendTaskMessage(p.target.taskId, { text: composed, follows_up_task_id: p.inlineQuotes.find((q) => q.kind === 'task')?.taskId ?? p.target.taskId, model: p.model, effort: p.effort });
    else if (p.target.kind === 'subagent') { const n = Number(p.target.subagentId.replace(/^task-/, '')); if (n > 0) await sendTaskMessage(n, { text: composed }); }
    else if (p.target.kind === 'project') {
      const rep = projectTasks.find((t) => t.status === 'working' || t.status === 'open') ?? projectTasks[0];
      if (rep) await sendTaskMessage(rep.id, { text: composed, model: p.model, effort: p.effort });
      else await createSession({ text: composed, project: p.target.slug, model: p.model, effort: p.effort });
      void loadTimeline(p.target.slug);
    } else await createSession({ text: composed, model: p.model, effort: p.effort });
    void refreshState(true);
  }
  return {
    get state() { return state; }, setStateForTest(next: HiveState) { state = next; loading = false; },
    get route() { return route; }, set route(v: MainRoute) { route = v; if (v !== 'project') { selectedTaskId = null; focusedSubagent = null; } },
    get projectSlug() { return projectSlug; }, get projectTab() { return projectTab; }, set projectTab(v: ProjectTab) { projectTab = v; selectedTaskId = null; },
    get selectedTaskId() { return selectedTaskId; }, set selectedTaskId(v: number | null) { selectedTaskId = v; },
    get settingsTab() { return settingsTab; }, set settingsTab(v: SettingsTab) { settingsTab = v; }, get settingsFocus() { return settingsFocus; },
    get devMode() { return devMode; }, set devMode(v: boolean) { devMode = v; }, get loading() { return loading; }, get error() { return error; },
    get now() { return now; }, tickNow() { now = Date.now(); },
    get contextMenu() { return contextMenu; }, set contextMenu(v: TaskContextMenuState | null) { contextMenu = v; },
    get lightbox() { return lightbox; }, set lightbox(v: { src: string; alt: string } | null) { lightbox = v; },
    get focusedSubagent() { return focusedSubagent; }, set focusedSubagent(v: { id: string; name: string } | null) { focusedSubagent = v; },
    get pendingQuote() { return pendingQuote; }, get projects() { return projects; }, get visibleTasks() { return visibleTasks; },
    get activeProject() { return activeProject; }, get projectTasks() { return projectTasks; }, get selectedTask() { return selectedTask; }, get composerTarget() { return composerTarget; },
    getOutcome: (tid: number): TaskOutcome | null => outcomeCache[tid] ?? null,
    isOutcomeLoading: (tid: number): boolean => Boolean(outcomeLoading[tid]),
    getTimeline: (slug: string): TimelinePrompt[] => timelineCache[slug.toLowerCase()] ?? [],
    subagentsForProject: (slug: string): HiveSubagent[] => {
      const pIds = new Set(state.tasks.filter((t) => String(t.project ?? '').toLowerCase() === slug.toLowerCase()).map((t) => t.id));
      return state.subagents.filter((s) => !slug || (s.task_id && pIds.has(s.task_id)) || (s.parent_task_id && pIds.has(s.parent_task_id)) || !s.parent_task_id);
    },
    refreshState, syncDevMode, toggleDevMode, loadOutcome, loadTimeline, toggleTaskRead, openProject, openTask, openSettings, queueQuote, handleComposerSubmit,
  };
}
export const hiveStore = createHiveStore();
