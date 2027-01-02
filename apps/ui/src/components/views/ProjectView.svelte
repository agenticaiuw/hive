<script lang="ts">
  import { fetchOlderDoneTasks, resumeTask } from '../../lib/api/task-api.js';
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { HiveTask, ProjectTab, TaskContextMenuState, TimelinePrompt } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskInProgress, isTaskNotStarted, isTaskUnread, taskDisplayTime } from '../../lib/utils/format.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import PromptTimeline from './PromptTimeline.svelte';

  type ThreadTask = HiveTask & { thread_root_id?: number; follows_up_id?: number };
  type OlderRes = HiveTask[] | { tasks?: HiveTask[]; has_more?: boolean } | void;
  type RowItem = { t: ThreadTask; done: boolean; unread: boolean; elapsed: string; parked: boolean };

  let { projectSlug, tab, tasks, prompts, now, unreadDoneCount = 0, draftTaskIds, hasMorePrompts, canLoadOlder = true, onloadearlierprompts, onloadolderdone, onopentask, onopenfile, onopenhivelink, oncontextmenu, onmarkallread, onresume, onlightbox, onopensubagent, onquote }: {
    projectSlug: string; tab: ProjectTab; tasks: HiveTask[]; prompts: TimelinePrompt[]; now: number; unreadDoneCount?: number; draftTaskIds?: ReadonlySet<number>; hasMorePrompts?: boolean; canLoadOlder?: boolean;
    onloadearlierprompts?: (beforeAt: number) => Promise<TimelinePrompt[] | { prompts?: TimelinePrompt[]; has_more?: boolean } | void> | void;
    onloadolderdone?: (opts: { beforeId: number; beforeUpdated: number }) => Promise<OlderRes> | OlderRes;
    onopentask: (id: number) => void; onopenfile: (opts: { path: string; commit?: string; diff?: string; line?: number }) => void; onopenhivelink?: (href: string) => void; oncontextmenu: (m: TaskContextMenuState) => void;
    onmarkallread?: () => void; onresume?: (id: number) => void | Promise<void>; onlightbox?: (img: { src: string; alt: string }) => void; onopensubagent?: (sub: { id: string; name: string; task_id?: number }) => void; onquote?: (q: InlineQuotePayload) => void;
  } = $props();

  let viewEl = $state<HTMLDivElement | null>(null), lastSlug = '', olderDone = $state<HiveTask[]>([]), loadingOlder = $state(false), moreDone = $state(true);
  let threadToggles = $state<Record<number, boolean>>({}), resuming = $state<Record<number, boolean>>({}), resumed = $state<Record<number, boolean>>({});
  $effect(() => { const slug = projectSlug; if (slug !== lastSlug) { lastSlug = slug; olderDone = []; loadingOlder = false; moreDone = true; threadToggles = {}; resuming = {}; resumed = {}; } });
  $effect(() => { const curTab = tab, slug = projectSlug; if (curTab !== 'prompts' && slug !== undefined && viewEl) { const host = (viewEl.closest('.workspace-scroll') as HTMLElement | null) ?? viewEl.parentElement; if (host && host !== document.body && host !== document.documentElement) host.scrollTop = 0; } });

  const mergedTasks = $derived.by<ThreadTask[]>(() => {
    const seen = new Set<number>(), out: ThreadTask[] = [];
    for (const t of [...tasks, ...olderDone]) { if (!t || seen.has(t.id)) continue; seen.add(t.id); out.push(t as ThreadTask); }
    return out;
  });
  const doneTasks = $derived(mergedTasks.filter(isTaskDone).sort((a, b) => taskDisplayTime(b) - taskDisplayTime(a) || b.id - a.id));
  const toRow = (t: ThreadTask): RowItem => { const done = isTaskDone(t), unread = done && isTaskUnread(t); return { t, done, unread, elapsed: formatWallClockElapsed(t, now), parked: tab === 'not_started' && t.status === 'idle' && !resumed[t.id] }; };
  const threadGroups = $derived.by(() => {
    const raw: ThreadTask[] = tab === 'not_started' ? mergedTasks.filter((t) => isTaskNotStarted(t) || t.status === 'needs') : tab === 'in_progress' ? mergedTasks.filter(isTaskInProgress) : tab === 'done' ? doneTasks : [];
    const byId = new Map(raw.map((t) => [t.id, t])), buckets = new Map<number, ThreadTask[]>(), order: number[] = [];
    for (const t of raw) {
      const trid = Number(t.thread_root_id || 0), fup = Number(t.follows_up_id || 0);
      const rk = trid > 0 ? trid : (fup > 0 && byId.has(fup) ? Number(byId.get(fup)?.thread_root_id || fup) : t.id);
      if (!buckets.has(rk)) { buckets.set(rk, []); order.push(rk); }
      buckets.get(rk)!.push(t);
    }
    return order.map((rk) => {
      const members = buckets.get(rk)!;
      if (members.length === 1) return { rootKey: rk, parent: toRow(members[0]!), children: [] as RowItem[], expanded: false };
      const asc = [...members].sort((a, b) => a.id - b.id), parent = members.find((m) => m.id === rk) ?? asc[0]!;
      const children = asc.filter((m) => m.id !== parent.id).map(toRow);
      const hasActive = members.some((m) => !isTaskDone(m)) || mergedTasks.some((x) => (x.id === rk || Number(x.thread_root_id || 0) === rk) && !isTaskDone(x));
      return { rootKey: rk, parent: toRow(parent), children, expanded: threadToggles[rk] ?? (hasActive || children.some((c) => c.unread)) };
    });
  });

  async function handleLoadOlderDone(): Promise<void> {
    if (loadingOlder) return; loadingOlder = true;
    const oldest = doneTasks.reduce<HiveTask | null>((a, t) => (!a || Number(t.updated ?? t.at ?? 0) < Number(a.updated ?? a.at ?? 0) ? t : a), null);
    const beforeId = oldest?.id ?? 0, beforeUpdated = Number(oldest?.updated ?? oldest?.at ?? 0);
    try {
      const res = onloadolderdone ? await onloadolderdone({ beforeId, beforeUpdated }) : await fetchOlderDoneTasks(projectSlug, beforeId, beforeUpdated);
      const incRaw = Array.isArray(res) ? res : (res && typeof res === 'object' ? (res.tasks ?? []) : null);
      if (incRaw) {
        const seen = new Set(mergedTasks.map((t) => t.id)), inc = incRaw.filter((t) => !seen.has(t.id));
        if (inc.length) olderDone = [...olderDone, ...inc];
        moreDone = !Array.isArray(res) && typeof res?.has_more === 'boolean' ? res.has_more : inc.length > 0;
      }
    } finally { loadingOlder = false; }
  }
  async function handleResume(id: number): Promise<void> {
    if (resuming[id]) return; resuming = { ...resuming, [id]: true };
    try { await resumeTask(id); await onresume?.(id); resumed = { ...resumed, [id]: true }; }
    finally { const next = { ...resuming }; delete next[id]; resuming = next; }
  }
  const openCtx = (e: MouseEvent, t: HiveTask): void => { e.preventDefault(); oncontextmenu({ taskId: t.id, title: cleanLabel(t.title), isUnread: isTaskUnread(t), x: e.clientX, y: e.clientY }); };
</script>

{#snippet taskRow(r: RowItem, childCount: number, rootKey: number, expanded: boolean)}
  <div class="pv-row-wrap">
    <button type="button" class={['flat-row pv-row-hit', r.done && !r.unread && 'is-read']} data-task-row={r.t.id} data-task-unread={r.unread ? '1' : '0'} onclick={() => onopentask(r.t.id)} oncontextmenu={(e) => openCtx(e, r.t)}>
      <span class="row-title">{cleanLabel(r.t.title)}</span>
      <span class="row-end">{#if draftTaskIds?.has(r.t.id)}<span class="pv-draft" data-task-draft={r.t.id} title="Unfinished draft"><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg><span>Draft</span></span>{/if}{#if r.t.status === 'needs'}<span class="pill alert">Needs input</span>{:else if r.t.status === 'working'}<span class="pill accent tabular" data-wall-clock="1">{r.elapsed || 'Working'}</span>{:else if r.parked}<span class="pill" data-parked-label={r.t.id}>Parked</span>{:else if r.unread}<span class="dot" aria-label="Unread"></span>{/if}{#if r.done}<span class="tabular">{formatRelativeTime(taskDisplayTime(r.t), now)}</span>{:else if r.t.status !== 'working' && r.elapsed}<span class="tabular">{r.elapsed}</span>{/if}</span>
    </button>
    {#if r.parked}<button type="button" class="btn pv-act" data-resume-task={r.t.id} disabled={Boolean(resuming[r.t.id])} onclick={() => void handleResume(r.t.id)}>{resuming[r.t.id] ? 'Resuming…' : 'Resume'}</button>{/if}
    {#if childCount > 0}<button type="button" class="btn ghost pv-act tabular" data-thread-toggle={rootKey} aria-expanded={expanded} aria-label="Toggle follow-up thread" onclick={() => { threadToggles = { ...threadToggles, [rootKey]: !expanded }; }}><span>{childCount}</span><ChevronIcon rotated={expanded} size={12} /></button>{/if}
  </div>
{/snippet}

<div class="col-wrap" data-view="project" data-project-slug={projectSlug} bind:this={viewEl}>
  {#if tab === 'prompts'}
    <PromptTimeline {projectSlug} {prompts} {tasks} {now} hasMore={hasMorePrompts} onloadearlier={onloadearlierprompts} {onopentask} {onopenfile} {onopenhivelink} {oncontextmenu} {onlightbox} {onopensubagent} {onquote} />
  {:else if threadGroups.length === 0}
    <div class="muted" style="padding:18px 0">{tab === 'not_started' ? 'Nothing waiting to start.' : tab === 'in_progress' ? 'Nothing running right now.' : 'No completed tasks yet.'}</div>
  {:else}
    {#if tab === 'done' && unreadDoneCount > 0 && onmarkallread}<div class="pv-mob-done-bar"><button type="button" class="btn ghost" data-project-mark-all-read="1" onclick={onmarkallread}>Mark all read</button></div>{/if}
    <div class="flat-list">
      {#each threadGroups as g (g.rootKey)}
        <div class="pv-thread" data-thread-group={g.children.length ? g.rootKey : undefined}>
          {@render taskRow(g.parent, g.children.length, g.rootKey, g.expanded)}
          {#if g.children.length > 0 && g.expanded}<div class="pv-children" data-thread-children={g.rootKey}>{#each g.children as c, ci (`${c.t.id}:${ci}`)}{@render taskRow(c, 0, g.rootKey, false)}{/each}</div>{/if}
        </div>
      {/each}
    </div>
    {#if canLoadOlder && tab === 'done' && doneTasks.length >= 15 && moreDone}<div class="pv-more-wrap"><button type="button" class="btn ghost" data-load-older-done="1" disabled={loadingOlder} onclick={() => void handleLoadOlderDone()}>{loadingOlder ? 'Loading older completed tasks…' : 'Load older completed tasks'}</button></div>{/if}
  {/if}
</div>
<style>
  .pv-row-wrap { display: flex; align-items: center; gap: 8px; border-bottom: 1px solid var(--line); } .pv-row-hit { flex: 1; min-width: 0; border-bottom: 0; }
  .pv-draft { display: inline-flex; align-items: center; gap: 3px; color: var(--muted); font-size: var(--t-meta); flex: none; }
  .pv-act { flex: none; padding: 4px 8px; } .pv-children { padding-left: 20px; } .pv-more-wrap { display: flex; justify-content: center; padding-top: 6px; }
</style>
