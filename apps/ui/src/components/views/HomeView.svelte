<script lang="ts">
  import { isOwnerWaiting } from '../../lib/stores/hive.svelte.js';
  import type { HiveProject, HiveTask, TaskContextMenuState } from '../../lib/types/hive.js';
  import { cleanLabel, formatRelativeTime, isTaskDone, isTaskUnread, projectLabel, taskDisplayTime } from '../../lib/utils/format.js';
  interface Props { projects: HiveProject[]; tasks: HiveTask[]; now: number; homeWaitingCount?: number; onopenproject?: (slug: string) => void; onopentask: (id: number) => void; onpark?: (id: number) => void; onmarkallread?: () => void; oncontextmenu: (m: TaskContextMenuState) => void; }
  let { projects, tasks, now, homeWaitingCount, onopentask, onpark, onmarkallread, oncontextmenu }: Props = $props();
  let showAllReview = $state(false);
  const CAP = 6;
  const dateLabel = $derived(new Intl.DateTimeFormat('en-US', { weekday: 'long', month: 'short', day: 'numeric' }).format(new Date(now || Date.now())));
  const waiting = $derived(tasks.filter(isOwnerWaiting).sort((a, b) => Number(b.updated ?? b.at ?? 0) - Number(a.updated ?? a.at ?? 0) || b.id - a.id));
  const runningCount = $derived(tasks.filter((t) => t.status === 'working').length), waitCount = $derived(homeWaitingCount ?? waiting.length);
  const readyToReview = $derived(tasks.filter((t) => isTaskDone(t) && isTaskUnread(t)).sort((a, b) => taskDisplayTime(b) - taskDisplayTime(a) || b.id - a.id)), shownReview = $derived(showAllReview ? readyToReview : readyToReview.slice(0, CAP));
  const projName = (slug?: string): string => { if (!slug) return ''; const hit = projects.find((p) => p.slug.toLowerCase() === slug.toLowerCase()); return hit ? projectLabel(hit) : cleanLabel(slug); };
  const rowMeta = (t: HiveTask): string => [projName(t.project), formatRelativeTime(taskDisplayTime(t), now)].filter(Boolean).join(', ');
  const ctx = (e: MouseEvent, t: HiveTask): void => { e.preventDefault(); oncontextmenu({ taskId: t.id, title: cleanLabel(t.title), isUnread: isTaskUnread(t), x: e.clientX, y: e.clientY }); };
</script>
<div class="col-wrap" data-view="home">
  <div class="home-head"><h1 class="page-h" data-home-date="1">{dateLabel}</h1><span class="muted tabular" data-home-summary="1">{waitCount} waiting on you, {runningCount} running</span></div>
  {#if waiting.length > 0}<section data-home-section="waiting"><div class="home-sec-head"><h2 class="sec-h">Waiting on you</h2><span class="sb-wait tabular">{waitCount}</span></div><div class="flat-list">{#each waiting as t, ti (`${t.id}:${ti}`)}<div class="home-row-wrap" data-task-row={t.id}><button type="button" class="home-row-hit" onclick={() => onopentask(t.id)} oncontextmenu={(e) => ctx(e, t)}><span class="row-title">{cleanLabel(t.title)}</span><span class="row-end tabular">{rowMeta(t)}</span></button>{#if onpark}<button type="button" class="home-park-btn" data-home-park={t.id} onclick={(e) => { e.stopPropagation(); onpark(t.id); }}>Park</button>{/if}</div>{/each}</div></section>{/if}
  {#if readyToReview.length > 0}<section data-home-section="ready-to-review"><div class="home-sec-head"><h2 class="sec-h">Ready to review</h2><span style="display:inline-flex;align-items:center;gap:8px">{#if readyToReview.length >= 2 && onmarkallread}<button type="button" class="btn ghost" data-home-mark-all-read="1" onclick={onmarkallread}>Mark all read</button>{/if}<span class="sb-unread tabular">{readyToReview.length}</span></span></div><div class="flat-list">{#each shownReview as t, ti (`${t.id}:${ti}`)}<button type="button" class="flat-row" data-task-row={t.id} onclick={() => onopentask(t.id)} oncontextmenu={(e) => ctx(e, t)}><span class="row-title">{cleanLabel(t.title)}</span><span class="row-end tabular">{rowMeta(t)}</span></button>{/each}{#if readyToReview.length > CAP}<button type="button" class="home-more-btn" data-home-show-all-review="1" onclick={() => { showAllReview = !showAllReview; }}>{showAllReview ? 'Show fewer' : `Show all ${readyToReview.length}`}</button>{/if}</div></section>{/if}
</div>
