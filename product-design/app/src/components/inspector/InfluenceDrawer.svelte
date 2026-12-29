<script lang="ts">
  import { archiveMemory, overrideRule } from '../../lib/api/client.js';
  import type { TaskInfluence } from '../../lib/types/hive.js';
  let { influences, oneditsettings, onoverride }: { influences: TaskInfluence[]; oneditsettings: (focus: string) => void; onoverride?: (inf: TaskInfluence, verdict: 'keep' | 'not_useful') => void } = $props();
  let verdicts = $state<Record<string, 'keep' | 'not_useful'>>({});
  const rows = $derived(influences.map((inf) => { const k = `${inf.kind}:${inf.id}`; return { inf, k, v: verdicts[k] }; }));
  async function decide(inf: TaskInfluence, verdict: 'keep' | 'not_useful'): Promise<void> {
    verdicts = { ...verdicts, [`${inf.kind}:${inf.id}`]: verdict };
    onoverride?.(inf, verdict);
    if (verdict === 'not_useful') try { if (inf.kind === 'rule') await overrideRule(inf.id); else await archiveMemory(inf.id); } catch {}
  }
</script>
<section class="drawer" data-influence-drawer="1" aria-label="Applied rules and memories">
  {#each rows as r (r.k)}
    <div class="flat-row" style="flex-direction:column;align-items:stretch;gap:6px" data-influence-item={r.k}>
      <div style="display:flex;align-items:center;justify-content:space-between;gap:8px"><span style="font-weight:500">{r.inf.title || r.inf.changed_to}</span><span class="pill">{r.inf.scope || 'Global'}</span></div>
      <div class="muted" style="display:flex;flex-direction:column;gap:2px">
        <div><span>Would have:</span> {r.inf.default_action}</div>
        <div style="color:var(--text)"><span>Changed to:</span> {r.inf.changed_to}</div>
      </div>
      <div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap">
        <button type="button" class={['btn', r.v === 'keep' && 'primary']} data-influence-keep={r.k} onclick={() => decide(r.inf, 'keep')}>Keep</button>
        <button type="button" class={['btn', r.v === 'not_useful' && 'primary']} data-influence-override={r.k} onclick={() => decide(r.inf, 'not_useful')}>Not useful</button>
        <button type="button" class="btn ghost" onclick={() => oneditsettings(r.k)}>Edit in Settings</button>
        {#if r.v}<span class="muted">{r.v === 'keep' ? 'Kept' : 'Marked not useful'}</span>{/if}
      </div>
    </div>
  {/each}
</section>
