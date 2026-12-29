<script lang="ts">
  import type { HiveTask, ProjectTab, TaskContextMenuState, TimelinePrompt } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskInProgress, isTaskNotStarted, isTaskUnread } from '../../lib/utils/format.js';
  import PromptTimeline from './PromptTimeline.svelte';
  let { projectSlug, tab, tasks, prompts, now, onopentask, onopenfile, oncontextmenu }: { projectSlug: string; tab: ProjectTab; tasks: HiveTask[]; prompts: TimelinePrompt[]; now: number; onopentask: (id: number) => void; onopenfile: (opts: { path: string; diff?: string }) => void; oncontextmenu: (m: TaskContextMenuState) => void } = $props();
  let viewEl = $state<HTMLDivElement | null>(null);
  const bucketRows = $derived.by(() => {
    const raw = tab === 'not_started' ? tasks.filter((t) => isTaskNotStarted(t) || t.status === 'needs') : tab === 'in_progress' ? tasks.filter(isTaskInProgress) : tab === 'done' ? tasks.filter(isTaskDone).sort((a, b) => Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)) : [];
    return raw.map((t) => { const done = isTaskDone(t), unread = done && isTaskUnread(t); return { t, done, unread, elapsed: formatWallClockElapsed(t, now) }; });
  });
  $effect(() => {
    const curTab = tab, slug = projectSlug;
    if (curTab !== 'prompts' && slug !== undefined && viewEl) {
      const host = (viewEl.closest('.workspace-scroll') as HTMLElement | null) ?? viewEl.parentElement;
      if (host && host !== document.body && host !== document.documentElement) host.scrollTop = 0;
    }
  });
</script>
<div class="col-wrap" data-view="project" data-project-slug={projectSlug} bind:this={viewEl}>
  {#if tab === 'prompts'}
    <PromptTimeline {projectSlug} {prompts} {tasks} {now} {onopentask} {onopenfile} {oncontextmenu} />
  {:else if bucketRows.length === 0}
    <div class="muted" style="padding:18px 0">{tab === 'not_started' ? 'Nothing waiting to start.' : tab === 'in_progress' ? 'Nothing running right now.' : 'No completed tasks yet.'}</div>
  {:else}
    <div class="flat-list">
      {#each bucketRows as r (r.t.id)}
        <button type="button" class={['flat-row', r.done && !r.unread && 'is-read']} data-task-row={r.t.id} data-task-unread={r.unread ? '1' : '0'} onclick={() => onopentask(r.t.id)} oncontextmenu={(e) => { e.preventDefault(); oncontextmenu({ taskId: r.t.id, title: cleanLabel(r.t.title), isUnread: isTaskUnread(r.t), x: e.clientX, y: e.clientY }); }}>
          <span class="row-title">{cleanLabel(r.t.title)}</span>
          <span class="row-end">
            {#if r.t.status === 'needs'}<span class="pill alert">Needs input</span>
            {:else if r.t.status === 'working'}<span class="pill accent tabular" data-wall-clock="1">{r.elapsed || 'Working'}</span>
            {:else if r.unread}<span class="dot" aria-label="Unread"></span>{/if}
            {#if r.done}<span class="tabular">{formatRelativeTime(r.t.updated ?? r.t.completed_at ?? r.t.at, now)}</span>
            {:else if r.t.status !== 'working' && r.elapsed}<span class="tabular">{r.elapsed}</span>{/if}
          </span>
        </button>
      {/each}
    </div>
  {/if}
</div>
