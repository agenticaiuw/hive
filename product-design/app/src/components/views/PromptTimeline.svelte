<script module lang="ts">
  const NEAR_BOTTOM_PX = 160;
  const savedScrollByHost = new WeakMap<HTMLElement, Map<string, { top: number; atBottom: boolean }>>();

  function findScrollHost(el: HTMLElement | null): HTMLElement | null {
    let cur = el?.parentElement ?? null;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      if (cur.classList.contains('workspace-scroll')) return cur;
      const inlineOy = cur.style?.overflowY ?? '';
      const oy = inlineOy || (typeof getComputedStyle === 'function' ? getComputedStyle(cur).overflowY : '');
      if (oy === 'auto' || oy === 'scroll' || oy === 'overlay') return cur;
      cur = cur.parentElement;
    }
    const fallback = el?.parentElement ?? null;
    return fallback && fallback !== document.body && fallback !== document.documentElement ? fallback : null;
  }

  function isNearBottom(host: HTMLElement): boolean {
    return Math.max(0, host.scrollHeight - host.scrollTop - host.clientHeight) <= NEAR_BOTTOM_PX;
  }

  function saveHostScroll(host: HTMLElement, scope: string): void {
    let map = savedScrollByHost.get(host);
    if (!map) { map = new Map(); savedScrollByHost.set(host, map); }
    map.set(scope, { top: Math.max(0, host.scrollTop), atBottom: isNearBottom(host) });
  }
</script>

<script lang="ts">
  import { fetchPromptTrace } from '../../lib/api/client.js';
  import type { HiveTask, NormalizedStep, TaskContextMenuState, TimelinePrompt } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskUnread } from '../../lib/utils/format.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ActivityTimeline from '../inspector/ActivityTimeline.svelte';
  import ChevronIcon from '../shared/ChevronIcon.svelte';

  let { projectSlug = '', prompts, tasks, now, onopentask, onopenfile, oncontextmenu }: { projectSlug?: string; prompts: TimelinePrompt[]; tasks: HiveTask[]; now: number; onopentask: (id: number) => void; onopenfile: (opts: { path: string; diff?: string }) => void; oncontextmenu: (m: TaskContextMenuState) => void } = $props();
  let listEl = $state<HTMLDivElement | null>(null);
  let openTraces = $state<Record<string, boolean>>({}), traceSteps = $state<Record<string, NormalizedStep[]>>({});
  const scopeKey = $derived(projectSlug.trim().toLowerCase() || '__default__');
  const rows = $derived.by(() => {
    const base: TimelinePrompt[] = prompts.length ? prompts : tasks.map((t) => ({ id: `t:${t.id}`, at: Number(t.at ?? t.updated ?? 0), text: (t.quote || cleanLabel(t.title)).trim(), tasks: [{ id: t.id, title: t.title, status: t.status, updated: t.updated, at: t.at, started_at: t.started_at, completed_at: t.completed_at, reviewed_at: t.reviewed_at, unread: isTaskUnread(t) }] }));
    return base.map((p) => ({
      p, isOpen: Boolean(openTraces[p.id]), hasTrace: Boolean(p.trace_summary?.has_trace || (p.trace_summary?.steps ?? 0) > 0),
      tasks: (p.tasks ?? []).map((pt) => { const live = tasks.find((x) => x.id === pt.id) ?? pt; const done = isTaskDone(live), unread = done && isTaskUnread(live); return { live, done, unread }; }),
    }));
  });

  let activeScope = '', initialScrolledScope = '', initialScrolledServerScope = '';
  let prevFirstId = '', prevLastId = '', prevCount = 0;
  let pendingAction: 'none' | 'initial' | 'bottom' | 'prepend' = 'none';
  let prependPrevHeight = 0, prependPrevTop = 0, pinnedToBottom = true;

  $effect(() => {
    const host = findScrollHost(listEl), scope = scopeKey;
    if (!host) return;
    const onScroll = (): void => {
      if (initialScrolledScope !== scope) return;
      pinnedToBottom = isNearBottom(host);
      saveHostScroll(host, scope);
    };
    host.addEventListener('scroll', onScroll, { passive: true });
    return () => { host.removeEventListener('scroll', onScroll); };
  });

  $effect.pre(() => {
    const scope = scopeKey, curRows = rows, hasServer = prompts.length > 0;
    const host = findScrollHost(listEl);
    if (scope !== activeScope) {
      if (activeScope && host) savedScrollByHost.get(host)?.delete(scope);
      activeScope = scope;
      initialScrolledScope = '';
      initialScrolledServerScope = '';
      prevFirstId = '';
      prevLastId = '';
      prevCount = 0;
      pinnedToBottom = true;
    }
    const firstId = curRows[0]?.p.id ?? '', lastId = curRows.at(-1)?.p.id ?? '', count = curRows.length;
    if (count === 0) {
      pendingAction = 'none';
    } else if (initialScrolledScope !== scope || (hasServer && initialScrolledServerScope !== scope)) {
      pendingAction = 'initial';
    } else if (prevFirstId && firstId !== prevFirstId && count > prevCount && curRows.some((r) => r.p.id === prevFirstId)) {
      pendingAction = 'prepend';
      prependPrevHeight = host?.scrollHeight ?? 0;
      prependPrevTop = host?.scrollTop ?? 0;
    } else if (lastId !== prevLastId || count !== prevCount) {
      const near = host ? isNearBottom(host) : pinnedToBottom;
      pendingAction = near ? 'bottom' : 'none';
    } else {
      pendingAction = 'none';
    }
    prevFirstId = firstId;
    prevLastId = lastId;
    prevCount = count;
  });

  $effect(() => {
    const scope = scopeKey, curRows = rows, hasServer = prompts.length > 0;
    const host = findScrollHost(listEl);
    if (!host || curRows.length === 0) return;
    const action = pendingAction;
    pendingAction = 'none';
    if (action === 'initial' || initialScrolledScope !== scope || (hasServer && initialScrolledServerScope !== scope)) {
      const saved = savedScrollByHost.get(host)?.get(scope);
      if (saved && !saved.atBottom) {
        host.scrollTop = saved.top;
        pinnedToBottom = isNearBottom(host);
      } else {
        host.scrollTop = host.scrollHeight;
        pinnedToBottom = true;
      }
      initialScrolledScope = scope;
      if (hasServer) initialScrolledServerScope = scope;
      saveHostScroll(host, scope);
    } else if (action === 'prepend') {
      const delta = Math.max(0, host.scrollHeight - prependPrevHeight);
      host.scrollTop = prependPrevTop + delta;
      pinnedToBottom = isNearBottom(host);
      saveHostScroll(host, scope);
    } else if (action === 'bottom') {
      host.scrollTop = host.scrollHeight;
      pinnedToBottom = true;
      saveHostScroll(host, scope);
    }
  });

  async function toggleTrace(pid: string): Promise<void> {
    const next = !openTraces[pid]; openTraces = { ...openTraces, [pid]: next };
    if (next && !traceSteps[pid] && !pid.startsWith('t:')) { try { traceSteps = { ...traceSteps, [pid]: normalizeActivitySteps(undefined, (await fetchPromptTrace(pid)).steps) }; } catch { traceSteps = { ...traceSteps, [pid]: [] }; } }
  }
</script>
<div class="timeline-list" data-prompt-timeline="1" bind:this={listEl}>
  {#each rows as item (item.p.id)}
    <div class="prompt-group" data-prompt-id={item.p.id}>
      <div class="owner-bubble">{item.p.text}</div>
      {#if item.p.at > 0}<span class="owner-meta tabular">{formatRelativeTime(item.p.at, now)}</span>{/if}
      {#if item.tasks.length}
        <div class="flat-list">
          {#each item.tasks as t (t.live.id)}
            <button type="button" class={['flat-row', t.done && !t.unread && 'is-read']} data-task-row={t.live.id} onclick={() => onopentask(t.live.id)} oncontextmenu={(e) => { e.preventDefault(); oncontextmenu({ taskId: t.live.id, title: cleanLabel(t.live.title), isUnread: t.unread, x: e.clientX, y: e.clientY }); }}>
              <span class="row-title">{cleanLabel(t.live.title)}</span>
              <span class="row-end">{#if t.live.status === 'needs'}<span class="pill alert">Needs input</span>{:else if t.live.status === 'working'}<span class="pill accent tabular">{formatWallClockElapsed(t.live, now) || 'Working'}</span>{:else if t.unread}<span class="dot"></span>{/if}{#if t.done}<span class="tabular">{formatRelativeTime(t.live.updated ?? t.live.at, now)}</span>{/if}</span>
            </button>
          {/each}
        </div>
      {/if}
      {#if item.hasTrace}
        <button type="button" class="drawer-toggle" aria-expanded={item.isOpen} onclick={() => toggleTrace(item.p.id)}><span>Activity</span><ChevronIcon rotated={item.isOpen} /></button>
        {#if item.isOpen}<ActivityTimeline steps={traceSteps[item.p.id] ?? []} defaultOpen={true} {onopenfile} />{/if}
      {/if}
    </div>
  {:else}<div class="muted" style="padding:18px 0">No prompts in this project yet.</div>{/each}
</div>
