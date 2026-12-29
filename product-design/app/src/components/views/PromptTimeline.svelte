<script lang="ts">
  import { fetchPromptTrace } from '../../lib/api/client.js';
  import type { HiveTask, NormalizedStep, TaskContextMenuState, TimelinePrompt } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskUnread } from '../../lib/utils/format.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import ActivityTimeline from '../inspector/ActivityTimeline.svelte';
  import ChevronIcon from '../shared/ChevronIcon.svelte';

  let { prompts, tasks, now, onopentask, onopenfile, oncontextmenu }: { prompts: TimelinePrompt[]; tasks: HiveTask[]; now: number; onopentask: (id: number) => void; onopenfile: (opts: { path: string; diff?: string }) => void; oncontextmenu: (m: TaskContextMenuState) => void } = $props();
  let openTraces = $state<Record<string, boolean>>({}), traceSteps = $state<Record<string, NormalizedStep[]>>({});
  const rows = $derived.by(() => {
    const base: TimelinePrompt[] = prompts.length ? prompts : tasks.map((t) => ({ id: `t:${t.id}`, at: Number(t.at ?? t.updated ?? 0), text: (t.quote || cleanLabel(t.title)).trim(), tasks: [{ id: t.id, title: t.title, status: t.status, updated: t.updated, at: t.at, started_at: t.started_at, completed_at: t.completed_at, reviewed_at: t.reviewed_at, unread: isTaskUnread(t) }] }));
    return base.map((p) => ({
      p, isOpen: Boolean(openTraces[p.id]), hasTrace: Boolean(p.trace_summary?.has_trace || (p.trace_summary?.steps ?? 0) > 0),
      tasks: (p.tasks ?? []).map((pt) => { const live = tasks.find((x) => x.id === pt.id) ?? pt; const done = isTaskDone(live), unread = done && isTaskUnread(live); return { live, done, unread }; }),
    }));
  });
  async function toggleTrace(pid: string): Promise<void> {
    const next = !openTraces[pid]; openTraces = { ...openTraces, [pid]: next };
    if (next && !traceSteps[pid] && !pid.startsWith('t:')) { try { traceSteps = { ...traceSteps, [pid]: normalizeActivitySteps(undefined, (await fetchPromptTrace(pid)).steps) }; } catch { traceSteps = { ...traceSteps, [pid]: [] }; } }
  }
</script>
<div class="timeline-list" data-prompt-timeline="1">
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
