<script lang="ts">
  import type { InlineQuotePayload } from '../../lib/types/composer.js';
  import type { ClarifyOption, HiveTask, TaskOutcome } from '../../lib/types/hive.js';
  import { parseDiffFileSummaries } from '../../lib/utils/diff.js';
  import { cleanLabel, formatRelativeTime, formatWallClockElapsed, parseOutcomeDeliverable } from '../../lib/utils/format.js';
  import { normalizeActivitySteps } from '../../lib/utils/steps.js';
  import FileTypeIcon from '../shared/FileTypeIcon.svelte';
  import ActivityTimeline from './ActivityTimeline.svelte';
  import InfluenceDrawer from './InfluenceDrawer.svelte';

  let { task, outcome, loading = false, devMode, now, onback, onopenfile, onopeninspector, oneditsettings, onlightbox, onquote }: {
    task: HiveTask; outcome: TaskOutcome | null; loading?: boolean; devMode: boolean; now: number; onback: () => void;
    onopenfile: (opts: { path: string; taskId?: number; diff?: string }) => void; onopeninspector: (tid: number) => void;
    oneditsettings: (focus: string) => void; onlightbox: (img: { src: string; alt: string }) => void; onquote: (q: InlineQuotePayload) => void;
  } = $props();
  let showInf = $state(false), lastTid = 0;
  $effect(() => { if (task.id !== lastTid) { lastTid = task.id; showInf = false; } });
  const influences = $derived(outcome?.influences ?? outcome?.recalled ?? []);
  const steps = $derived(normalizeActivitySteps(outcome?.normalized_steps, outcome?.steps));
  const deliverable = $derived(parseOutcomeDeliverable(outcome?.outcome || task.outcome || ''));
  const editedFiles = $derived(parseDiffFileSummaries(outcome?.outcome_diff || task.outcome_diff));
  const elapsed = $derived(formatWallClockElapsed({ status: outcome?.status ?? task.status, started_at: outcome?.started_at ?? task.started_at, completed_at: outcome?.completed_at ?? task.completed_at, at: outcome?.at ?? task.at, updated: outcome?.updated ?? task.updated }, now));
  const stPill = $derived.by(() => { const s = outcome?.status ?? task.status; return s === 'working' ? { label: 'Working', cls: 'accent' } : s === 'needs' ? { label: task.needs_is_error ? 'Error' : 'Needs input', cls: 'alert' } : null; });
  const clarifyOpts = $derived<ClarifyOption[]>((outcome?.clarify?.options ?? []).map((o) => (typeof o === 'string' ? { label: o, value: o } : o)));
</script>
<div class="col-wrap" data-task-detail={task.id}>
  <div style="display:flex;flex-direction:column;gap:8px">
    <div style="display:flex;align-items:center;justify-content:space-between;gap:10px">
      <div style="display:flex;align-items:center;gap:8px;min-width:0">
        <button type="button" class="btn ghost" onclick={onback}>Back</button>
        <h1 class="page-h trunc">{cleanLabel(outcome?.title || task.title)}</h1>
        {#if stPill}<span class={['pill', stPill.cls]}>{stPill.label}</span>{/if}
      </div>
      {#if devMode}<button type="button" class="btn" data-open-dev-inspector="1" onclick={() => onopeninspector(task.id)}>Inspect</button>{/if}
    </div>
    <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap">
      {#if elapsed}<span class="muted tabular" data-wall-clock="1">{elapsed}</span>{/if}
      {#if outcome?.updated || task.updated}<span class="faint tabular">{formatRelativeTime(outcome?.updated ?? task.updated, now)}</span>{/if}
      {#if influences.length > 0}
        <button type="button" class="pill accent" data-influence-chip="1" aria-expanded={showInf} onclick={() => { showInf = !showInf; }}>
          Adjusted by {influences.length} {influences.length === 1 ? 'rule & memory' : 'rules & memories'}
        </button>
      {/if}
    </div>
  </div>
  {#if showInf && influences.length > 0}<InfluenceDrawer {influences} {oneditsettings} />{/if}
  <section class="outcome-card" data-outcome-card="1">
    {#if loading && !outcome}<div class="muted">Loading deliverable…</div>
    {:else if outcome?.outcome_html}<iframe title={cleanLabel(task.title)} src={`/api/tasks/${task.id}/outcome/view`} sandbox="allow-scripts allow-popups" style="width:100%;min-height:320px;border:0;border-radius:8px;background:var(--bg)"></iframe>
    {:else}
      {#if deliverable.summaryHtml}<div>{@html deliverable.summaryHtml}</div>{:else}<div class="muted">{task.status === 'working' ? 'Working on your request…' : 'No summary recorded yet.'}</div>{/if}
      {#if deliverable.visuals.length > 0}<div class="outcome-visuals">{#each deliverable.visuals as v (v.src)}<button type="button" onclick={() => onlightbox(v)}><img src={v.src} alt={v.alt} class="visual-thumb" /></button>{/each}</div>{/if}
    {/if}
  </section>
  {#if editedFiles.length > 0}
    <section class="flat-list" data-edited-files="1">
      {#each editedFiles as f (f.path)}
        <button type="button" class="flat-row" data-open-edited-file={f.path} onclick={() => onopenfile({ path: f.path, taskId: task.id, diff: f.diff })}>
          <span class="step-main"><FileTypeIcon path={f.path} /><code class="step-path">{f.path}</code></span>
          <span class="row-end tabular"><span class="diff-add">+{f.added}</span><span class="diff-del">-{f.removed}</span></span>
        </button>
      {/each}
    </section>
  {/if}
  {#if task.status === 'needs' && (outcome?.clarify || task.need)}
    <section class="outcome-card" data-decision-card="1">
      <div style="font-weight:500">{outcome?.clarify?.question || task.need}</div>
      {#if clarifyOpts.length > 0}<div style="display:flex;gap:8px;flex-wrap:wrap">{#each clarifyOpts as opt (opt.label)}<button type="button" class={['btn', opt.recommended && 'primary']} onclick={() => onquote({ id: `dec-${task.id}-${opt.label}`, kind: 'decision', label: opt.label, text: opt.value ?? opt.label, taskId: task.id })}>{opt.label}</button>{/each}</div>{/if}
    </section>
  {/if}
  <ActivityTimeline {steps} onopenfile={(o) => onopenfile({ ...o, taskId: task.id })} />
</div>
