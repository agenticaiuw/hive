<script lang="ts">
  import { fetchProviderAccounts, parkTask, resumeTask, submitStructuredClarify, updateTaskProviderAndResume, type ClarifyField, type ClarifyFieldOption, type ExtendedTaskClarify, type ProviderAccountInfo } from '../../lib/api/task-api.js';
  import type { ClarifyOption, HiveTask, TaskClarify } from '../../lib/types/hive.js';
  import { linkifyPlainText } from '../../lib/utils/format.js';
  import { handleHiveLinkClick } from '../../lib/utils/hive-links.js';

  let { task, clarify = null, why = '', need = '', isError = false, provider = '', onchoose, onsubmitted, onpark, onresume, onopenhivelink }: {
    task: HiveTask; clarify?: ExtendedTaskClarify | TaskClarify | null; why?: string; need?: string; isError?: boolean; provider?: string;
    onchoose?: (opt: ClarifyOption, index: number) => void; onsubmitted?: (taskId: number) => void; onpark?: (taskId: number) => void; onresume?: (taskId: number) => void; onopenhivelink?: (href: string) => void;
  } = $props();

  const isTrue = (v: unknown): boolean => ['true', 'yes', '1', 'on', 'confirmed'].includes(String(v ?? '').trim().toLowerCase());
  const normOpts = (raw: unknown): ClarifyFieldOption[] => Array.isArray(raw) ? raw.map((o) => typeof o === 'string' ? { value: o, label: o } : { value: String((o as ClarifyFieldOption).value ?? (o as ClarifyFieldOption).label ?? ''), label: String((o as ClarifyFieldOption).label ?? (o as ClarifyFieldOption).value ?? ''), detail: (o as ClarifyFieldOption).detail, recommended: (o as ClarifyFieldOption).recommended }).filter((o) => o.label) : [];
  const normField = (raw: Record<string, unknown>, i: number): ClarifyField => {
    const k = String(raw.kind ?? (raw.multiline ? 'textarea' : 'text')).toLowerCase();
    return { id: String(raw.id ?? `f${i}`), label: String(raw.label ?? raw.id ?? `Field ${i + 1}`), kind: (['choice', 'multi', 'text', 'textarea', 'toggle', 'confirm'].includes(k) ? k : 'text') as ClarifyField['kind'], options: normOpts(raw.options), default: raw.default, placeholder: raw.placeholder ? String(raw.placeholder) : '', hint: raw.hint ? String(raw.hint) : '', required: Boolean(raw.required), mono: Boolean(raw.mono) };
  };
  const initVal = (f: ClarifyField): string => f.kind === 'toggle' || f.kind === 'confirm' ? (isTrue(f.default) ? 'true' : 'false') : f.kind === 'multi' ? (Array.isArray(f.default) ? f.default.map((x) => String(x).trim()).filter(Boolean).join(', ') : String(f.default ?? '').trim()) : (String(f.default ?? '').trim() || (f.kind === 'choice' && !f.required ? ((f.options?.[0] as ClarifyFieldOption | undefined)?.value ?? '') : ''));

  let vals = $state<Record<string, string>>({}), attempted = $state(false), busy = $state(false), err = $state(''), doneMsg = $state('');
  let localStatus = $state<'' | 'idle' | 'resumed'>(''), accounts = $state<ProviderAccountInfo[]>([]), lastKey = '';

  const fields = $derived<ClarifyField[]>((clarify?.fields ?? []).map((f, i) => normField(f as Record<string, unknown>, i)));
  const options = $derived<ClarifyOption[]>((clarify?.options ?? []).map((o) => (typeof o === 'string' ? { label: o, value: o } : o)));
  const defaults = $derived<Record<string, string>>(Object.fromEntries(fields.map((f) => [f.id, initVal(f)])));
  const effStatus = $derived(localStatus === 'idle' ? 'idle' : localStatus === 'resumed' ? 'working' : task.status);
  const showError = $derived(effStatus === 'needs' && (isError || Boolean(task.needs_is_error)));
  const isModified = $derived(fields.some((f) => (vals[f.id] ?? '').trim() !== (defaults[f.id] ?? '').trim()));
  const missingIds = $derived(new Set(fields.filter((f) => f.required && (f.kind === 'confirm' ? !isTrue(vals[f.id]) : !(vals[f.id] ?? '').trim())).map((f) => f.id)));
  const promptText = $derived((clarify?.question || need || task.need || '').trim()), whyText = $derived((clarify?.why || why || task.why || '').trim());
  const showWhy = $derived(Boolean(whyText && (!promptText || !promptText.toLowerCase().includes(whyText.slice(0, 24).toLowerCase()))));
  const signedInAccounts = $derived(accounts.filter((a) => a.signed_in !== false));

  $effect(() => {
    const key = `${task.id}:${task.status}:${fields.map((f) => `${f.id}=${defaults[f.id] ?? ''}`).join('&')}`;
    if (key !== lastKey) { lastKey = key; vals = { ...defaults }; attempted = false; err = ''; doneMsg = ''; localStatus = ''; }
  });
  $effect(() => { if (!showError) return; let ok = true; void fetchProviderAccounts().then((l) => { if (ok) accounts = l; }); return () => { ok = false; }; });

  const multiItems = (id: string): string[] => (vals[id] ?? '').split(',').map((s) => s.trim()).filter(Boolean);
  const isPicked = (f: ClarifyField, v: string): boolean => f.kind === 'multi' ? multiItems(f.id).includes(v) : vals[f.id] === v;
  const toggleMulti = (id: string, v: string): void => { const cur = multiItems(id); vals = { ...vals, [id]: (cur.includes(v) ? cur.filter((x) => x !== v) : [...cur, v]).join(', ') }; };
  async function runBusy(fn: () => Promise<void>, fallbackErr: string): Promise<void> {
    if (busy) return; busy = true; err = '';
    try { await fn(); } catch (e) { err = e instanceof Error ? e.message : fallbackErr; } finally { busy = false; }
  }
  const submitFields = (): Promise<void> => {
    attempted = true; err = ''; if (missingIds.size > 0) return Promise.resolve();
    const answers = Object.fromEntries(fields.map((f) => [f.id, (vals[f.id] ?? '').trim()]));
    const answer = fields.map((f) => `- ${f.label}: ${f.kind === 'toggle' ? (isTrue(vals[f.id]) ? 'Yes' : 'No') : f.kind === 'confirm' ? (isTrue(vals[f.id]) ? 'Confirmed' : 'Not confirmed') : (answers[f.id] || '(blank)')}`).join('\n');
    return runBusy(async () => { await submitStructuredClarify(task.id, { answers, answer }); doneMsg = 'Response submitted'; onsubmitted?.(task.id); }, 'Unable to submit response.');
  };
  const pickOption = (opt: ClarifyOption, idx: number): Promise<void> => onchoose ? (onchoose(opt, idx), Promise.resolve()) : runBusy(async () => { await submitStructuredClarify(task.id, { choice: opt.value ?? opt.label, answer: opt.value ?? opt.label, detail: opt.detail, option_index: idx }); doneMsg = 'Choice submitted'; onsubmitted?.(task.id); }, 'Unable to send choice.');
  const handlePark = (): Promise<void> => runBusy(async () => { await parkTask(task.id); localStatus = 'idle'; onpark?.(task.id); }, 'Unable to park task.');
  const handleResume = (): Promise<void> => runBusy(async () => { await resumeTask(task.id); localStatus = 'resumed'; doneMsg = 'Task resumed'; onresume?.(task.id); }, 'Unable to resume task.');
  const handleRetry = (prov: string): Promise<void> => runBusy(async () => { if (prov) await updateTaskProviderAndResume(task.id, prov); else await resumeTask(task.id, true); localStatus = 'resumed'; doneMsg = 'Retrying task'; onresume?.(task.id); }, 'Unable to retry task.');
  const onLinkClick = (e: MouseEvent): void => { handleHiveLinkClick(e, { onopenhivelink }); };
</script>
{#if effStatus === 'idle'}
  <section class="sr-wrap" data-parked-bar={task.id}><div class="sr-head"><span class="muted">Parked for later</span><button type="button" class="btn primary" data-resume-task={task.id} disabled={busy} onclick={() => void handleResume()}>{busy ? 'Resuming…' : 'Resume'}</button></div>{#if err}<div class="sr-err-txt">{err}</div>{/if}</section>
{:else if doneMsg}
  <section class="sr-wrap" data-review-done={task.id}><span class="sr-ok">{doneMsg}</span></section>
{:else if showError}
  <section class="sr-wrap sr-err" data-needs-error-card={task.id}>
    <div class="sr-head"><span class="sr-alert-lbl">Needs attention</span><button type="button" class="btn ghost" data-park-task={task.id} disabled={busy} onclick={() => void handlePark()}>Park for later</button></div>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    {#if whyText}<div class="sr-q" onclick={onLinkClick}>{@html linkifyPlainText(whyText)}</div>{/if}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    {#if promptText && promptText !== whyText}<div class="muted" onclick={onLinkClick}>{@html linkifyPlainText(promptText)}</div>{/if}
    <div class="sr-acts">
      {#if signedInAccounts.length > 0}{#each signedInAccounts as acc, i (acc.id)}<button type="button" class={['btn', (provider ? acc.id === provider : i === 0) && 'primary']} data-retry-provider={acc.id} disabled={busy} onclick={() => void handleRetry(acc.id)}>{provider && acc.id !== provider ? `Switch to ${acc.label || acc.id}` : `Retry with ${acc.label || acc.id}`}</button>{/each}
      {:else}<button type="button" class="btn primary" data-retry-task={task.id} disabled={busy} onclick={() => void handleRetry(provider)}>Retry task</button>{/if}
    </div>{#if err}<div class="sr-err-txt">{err}</div>{/if}
  </section>
{:else if fields.length > 0 || options.length > 0 || (effStatus === 'needs' && (promptText || whyText))}
  <section class="sr-wrap" data-decision-card="1" data-structured-review={task.id}>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="sr-head"><div class="sr-q" onclick={onLinkClick}>{@html linkifyPlainText(promptText || 'Review details before continuing')}</div><div class="sr-acts">{#if fields.length > 0 && isModified}<button type="button" class="btn ghost" data-reset-defaults="1" disabled={busy} onclick={() => { vals = { ...defaults }; attempted = false; err = ''; }}>Reset</button>{/if}{#if effStatus === 'needs'}<button type="button" class="btn ghost" data-park-task={task.id} disabled={busy} onclick={() => void handlePark()}>Park for later</button>{/if}</div></div>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    {#if showWhy}<div class="muted" onclick={onLinkClick}>{@html linkifyPlainText(whyText)}</div>{/if}
    {#if fields.length > 0}
      <div class="sr-fields">
        {#each fields as f (f.id)}
          <div class="sr-field" data-field-id={f.id}>
            {#if f.kind === 'choice' || f.kind === 'multi'}
              <div class="sr-lbl">{f.label}{#if f.required}<span class="sr-alert-lbl">Required</span>{/if}</div>
              <div class="sr-acts">{#each normOpts(f.options) as o (o.value)}<button type="button" class={['btn', isPicked(f, o.value) && 'sr-picked']} aria-pressed={isPicked(f, o.value)} data-field-opt={`${f.id}:${o.value}`} onclick={() => { if (f.kind === 'multi') toggleMulti(f.id, o.value); else vals = { ...vals, [f.id]: o.value }; }}>{o.label}</button>{/each}</div>
            {:else if f.kind === 'toggle' || f.kind === 'confirm'}
              <div class="sr-head"><span class="sr-lbl">{f.label}</span><button type="button" class={['btn', isTrue(vals[f.id]) && 'sr-picked']} role={f.kind === 'toggle' ? 'switch' : 'checkbox'} aria-checked={isTrue(vals[f.id])} data-field-toggle={f.id} onclick={() => { vals = { ...vals, [f.id]: isTrue(vals[f.id]) ? 'false' : 'true' }; }}>{f.kind === 'confirm' ? (isTrue(vals[f.id]) ? 'Confirmed' : 'Mark confirmed') : (isTrue(vals[f.id]) ? 'On' : 'Off')}</button></div>
            {:else if f.kind === 'textarea'}
              <label class="sr-lbl" for={`sr-${task.id}-${f.id}`}>{f.label}</label><textarea id={`sr-${task.id}-${f.id}`} class="in-field sr-ta" rows={3} placeholder={f.placeholder || f.label} data-field-input={f.id} value={vals[f.id] ?? ''} oninput={(e) => { vals = { ...vals, [f.id]: (e.currentTarget as HTMLTextAreaElement).value }; }}></textarea>
            {:else}
              <label class="sr-lbl" for={`sr-${task.id}-${f.id}`}>{f.label}</label><input id={`sr-${task.id}-${f.id}`} type="text" class={['in-field', f.mono && 'sr-mono']} placeholder={f.placeholder || f.label} data-field-input={f.id} value={vals[f.id] ?? ''} oninput={(e) => { vals = { ...vals, [f.id]: (e.currentTarget as HTMLInputElement).value }; }} />
            {/if}
            {#if attempted && missingIds.has(f.id)}<div class="sr-err-txt" role="alert">{f.kind === 'confirm' ? 'Confirmation required.' : 'This field is required.'}</div>{/if}
          </div>
        {/each}
      </div>
      <div class="sr-acts"><button type="button" class="btn primary" data-submit-review="1" disabled={busy} onclick={() => void submitFields()}>{busy ? 'Submitting…' : isModified ? 'Submit response' : 'Approve defaults'}</button></div>
    {:else if options.length > 0}
      <div class="sr-acts">{#each options as opt, i (opt.label)}<button type="button" class={['btn', opt.recommended && 'primary']} data-clarify-option={opt.value ?? opt.label} disabled={busy} onclick={() => void pickOption(opt, i)}>{opt.label}</button>{/each}</div>
    {/if}
    {#if err}<div class="sr-err-txt" role="alert">{err}</div>{/if}
  </section>
{/if}
<style>
  .sr-wrap { display: flex; flex-direction: column; gap: 10px; padding: 12px 0; border-top: 1px solid var(--line); border-bottom: 1px solid var(--line); }
  .sr-err { padding: 12px 14px; border-radius: var(--r-control); background: var(--alert-bg); border-top: 1px solid var(--alert-line); border-bottom: 1px solid var(--alert-line); }
  .sr-head, .sr-acts { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; } .sr-head { justify-content: space-between; }
  .sr-q { font-weight: 500; color: var(--text); } .sr-fields { display: flex; flex-direction: column; gap: 10px; }
  .sr-field { display: flex; flex-direction: column; gap: 6px; padding-top: 8px; border-top: 1px solid var(--line); }
  .sr-lbl { display: inline-flex; align-items: center; gap: 8px; font-size: var(--t-meta); color: var(--muted); }
  .sr-alert-lbl, .sr-err-txt { font-size: var(--t-meta); color: var(--alert); } .sr-ok { font-size: var(--t-meta); color: var(--good); font-weight: 500; }
  .sr-picked { background: var(--accent-bg); color: var(--link); border-color: var(--accent); } .sr-ta { resize: vertical; min-height: 64px; } .sr-mono { font-family: var(--mono); }
  .sr-wrap :global(.hive-link) { color: var(--link); text-decoration: none; } .sr-wrap :global(.hive-link:hover) { text-decoration: underline; }
</style>
