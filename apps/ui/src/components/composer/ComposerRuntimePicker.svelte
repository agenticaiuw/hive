<script lang="ts">
  import type { ResolvedComposerRuntime } from '../../lib/utils/composer-runtime.js';
  import { effortOptionLabel, modelOptionLabel } from '../../lib/utils/composer-runtime.js';

  let { runtime, disabled = false, onopen, onselectprovider, onselectmodel, onselecteffort }: {
    runtime: ResolvedComposerRuntime; disabled?: boolean; onopen?: () => void;
    onselectprovider?: (id: string) => void; onselectmodel?: (m: string) => void; onselecteffort?: (e: string) => void;
  } = $props();
  let wrapEl = $state<HTMLDivElement | null>(null), openMenu = $state<'model' | 'effort' | null>(null);
  const curEff = $derived(runtime.shownEffort || 'default');
  const toggle = (m: 'model' | 'effort'): void => { if (disabled) return; openMenu = openMenu === m ? null : m; if (openMenu) onopen?.(); };
  const onWinClick = (e: MouseEvent): void => { if (openMenu && !(e.target instanceof Node && wrapEl?.contains(e.target))) openMenu = null; };
  const onWinKey = (e: KeyboardEvent): void => { if (openMenu && e.key === 'Escape') { e.preventDefault(); openMenu = null; } };
</script>
<svelte:window onclick={onWinClick} onkeydown={onWinKey} />
<div class="rt-pick-wrap" bind:this={wrapEl}>
  <div class="rt-pick-anchor">
    <button type="button" class={['dock-btn rt-pick-btn', openMenu === 'model' && 'is-active']} data-composer-model="1" aria-haspopup="menu" aria-expanded={openMenu === 'model'} aria-label={`AI and model: ${runtime.modelSummary}`} title={`AI and model (${runtime.modelSummary})`} {disabled} onclick={() => toggle('model')}>
      <svg class="rt-ic" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="4" y1="6" x2="20" y2="6"/><line x1="4" y1="12" x2="20" y2="12"/><line x1="4" y1="18" x2="20" y2="18"/><circle cx="9" cy="6" r="2" fill="currentColor"/><circle cx="15" cy="12" r="2" fill="currentColor"/><circle cx="11" cy="18" r="2" fill="currentColor"/></svg>
      <span class="rt-pick-lbl trunc">{runtime.modelSummary}</span>
    </button>
    {#if openMenu === 'model'}
      <div class="rt-pop rt-pop-model" role="menu" aria-label="AI provider and model" data-composer-model-popover="1">
        <div class="rt-sec-hd">AI</div>
        {#each runtime.providerChoices as p (p.id)}
          <button type="button" role="menuitemradio" aria-checked={p.id === runtime.shownProviderId} class={['rt-row', p.id === runtime.shownProviderId && 'is-selected']} data-composer-provider-opt={p.id} onclick={() => { onselectprovider?.(p.id); openMenu = null; }}><span class="trunc">{p.label || p.id}</span>{#if p.id === runtime.shownProviderId}<span class="rt-chk" aria-hidden="true">✓</span>{/if}</button>
        {:else}<div class="rt-empty">Loading providers…</div>{/each}
        <div class="rt-div"></div>
        <div class="rt-sec-hd">Model</div>
        {#each runtime.shownModelChoices as m (m)}
          <button type="button" role="menuitemradio" aria-checked={m === runtime.shownModel} class={['rt-row', m === runtime.shownModel && 'is-selected']} data-composer-model-opt={m} onclick={() => { onselectmodel?.(m); openMenu = null; }}><span class="trunc">{modelOptionLabel(m, runtime.shownDefaultModel)}</span>{#if m === runtime.shownModel}<span class="rt-chk" aria-hidden="true">✓</span>{/if}</button>
        {:else}<div class="rt-empty">Loading models…</div>{/each}
      </div>
    {/if}
  </div>
  <div class="rt-pick-anchor">
    <button type="button" class={['dock-btn rt-pick-btn', openMenu === 'effort' && 'is-active']} data-composer-effort="1" aria-haspopup="menu" aria-expanded={openMenu === 'effort'} aria-label={`Reasoning effort: ${runtime.effortSummary}`} title="Reasoning effort" {disabled} onclick={() => toggle('effort')}>
      <svg class="rt-ic" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 14l4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/></svg>
      <span>{runtime.effortSummary}</span>
    </button>
    {#if openMenu === 'effort'}
      <div class="rt-pop rt-pop-effort" role="menu" aria-label="Reasoning effort" data-composer-effort-popover="1">
        <div class="rt-sec-hd">Effort</div>
        {#if !runtime.shownDefaultEffort}<button type="button" role="menuitemradio" aria-checked={curEff === 'default'} class={['rt-row', curEff === 'default' && 'is-selected']} data-composer-effort-opt="default" onclick={() => { onselecteffort?.('default'); openMenu = null; }}><span>Default</span>{#if curEff === 'default'}<span class="rt-chk" aria-hidden="true">✓</span>{/if}</button>{/if}
        {#each runtime.shownEffortChoices as eff (eff)}
          <button type="button" role="menuitemradio" aria-checked={curEff === eff} class={['rt-row', curEff === eff && 'is-selected']} data-composer-effort-opt={eff} onclick={() => { onselecteffort?.(eff); openMenu = null; }}><span>{effortOptionLabel(eff, runtime.shownDefaultEffort)}</span>{#if curEff === eff}<span class="rt-chk" aria-hidden="true">✓</span>{/if}</button>
        {/each}
      </div>
    {/if}
  </div>
</div>
<style>
  .rt-pick-wrap, .rt-pick-anchor { display: inline-flex; align-items: center; min-width: 0; } .rt-pick-wrap { gap: 4px; } .rt-pick-anchor { position: relative; }
  .rt-pick-btn { display: inline-flex; align-items: center; gap: 5px; max-width: 220px; padding: 4px 8px; border-radius: var(--r-control); font-size: var(--t-meta); color: var(--muted); cursor: pointer; white-space: nowrap; }
  .rt-pick-btn:hover:not(:disabled), .rt-pick-btn.is-active { background: var(--surface-2); color: var(--text); } .rt-pick-btn:disabled { opacity: 0.4; cursor: default; }
  .rt-pick-lbl { min-width: 0; } .rt-ic { flex: none; opacity: 0.85; }
  .rt-pop { position: absolute; left: 0; bottom: calc(100% + 6px); z-index: 50; padding: 6px; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--strong); box-shadow: 0 12px 32px rgb(0 0 0 / 0.5); display: flex; flex-direction: column; gap: 2px; max-height: 320px; overflow-y: auto; }
  .rt-pop-model { min-width: 230px; max-width: 300px; } .rt-pop-effort { min-width: 170px; }
  .rt-sec-hd { padding: 4px 8px 2px; font-size: 11px; font-weight: 600; color: var(--faint); } .rt-div { height: 1px; margin: 4px 2px; background: var(--line); } .rt-empty { padding: 6px 8px; font-size: var(--t-meta); color: var(--faint); }
  .rt-row { width: 100%; display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 6px 8px; border-radius: 6px; font-size: var(--t-meta); color: var(--text); text-align: left; cursor: pointer; }
  .rt-row:hover { background: var(--surface-3); } .rt-row.is-selected { background: var(--accent-bg); color: var(--link); } .rt-chk { flex: none; font-size: 12px; color: var(--link); }
</style>
