<script lang="ts">
  import type { HiveProject, HiveTask, TaskContextMenuState } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, isTaskDone, isTaskUnread, projectLabel } from '../../lib/utils/format.js';
  let { projects, tasks, now, onopenproject, onopentask, oncontextmenu }: { projects: HiveProject[]; tasks: HiveTask[]; now: number; onopenproject: (slug: string) => void; onopentask: (id: number) => void; oncontextmenu: (m: TaskContextMenuState) => void } = $props();
  const attention = $derived(tasks.filter((t) => t.status === 'needs' || (isTaskDone(t) && isTaskUnread(t))).sort((a, b) => Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0)));
  const active = $derived(tasks.filter((t) => t.status === 'working'));
  const ctx = (e: MouseEvent, t: HiveTask): void => { e.preventDefault(); oncontextmenu({ taskId: t.id, title: cleanLabel(t.title), isUnread: isTaskUnread(t), x: e.clientX, y: e.clientY }); };
</script>
<div class="col-wrap" data-view="home">
  {#if attention.length > 0}
    <section><h2 class="sec-h" style="margin-bottom:8px">Needs your attention</h2><div class="flat-list">
      {#each attention as t (t.id)}
        <button type="button" class="flat-row" data-task-row={t.id} onclick={() => onopentask(t.id)} oncontextmenu={(e) => ctx(e, t)}>
          <span class="row-title">{cleanLabel(t.title)}</span>
          <span class="row-end">{#if t.status === 'needs'}<span class="pill alert">Needs input</span>{:else}<span class="dot"></span>{/if}<span class="tabular">{formatRelativeTime(t.updated ?? t.at, now)}</span></span>
        </button>
      {/each}
    </div></section>
  {/if}
  {#if active.length > 0}
    <section><h2 class="sec-h" style="margin-bottom:8px">In progress</h2><div class="flat-list">
      {#each active as t (t.id)}
        <button type="button" class="flat-row" data-task-row={t.id} onclick={() => onopentask(t.id)} oncontextmenu={(e) => ctx(e, t)}>
          <span class="row-title">{cleanLabel(t.title)}</span><span class="row-end tabular">{formatWallClockElapsed(t, now) || 'Working'}</span>
        </button>
      {/each}
    </div></section>
  {/if}
  <section><h2 class="sec-h" style="margin-bottom:8px">Projects</h2><div class="flat-list">
    {#each projects as p (p.slug)}
      <button type="button" class="flat-row" onclick={() => onopenproject(p.slug)}><span class="row-title">{projectLabel(p)}</span><span class="row-end">{formatRelativeTime(p.last_outcome_at ?? p.created_at, now)}</span></button>
    {:else}<div class="muted" style="padding:12px 0">Start a new prompt below to create your first task.</div>{/each}
  </div></section>
</div>
