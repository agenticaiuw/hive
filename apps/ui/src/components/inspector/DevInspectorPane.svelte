<script lang="ts">
  import { fetchTaskInspector, setApprovalPolicy, setAutonomyMode } from '../../lib/api/client.js';
  import type { DevInspectorData } from '../../lib/types/hive.js';

  type AutonomyMode = 'standard' | 'high' | 'autopilot';
  const AUTONOMY_MODES: ReadonlyArray<{ value: AutonomyMode; label: string }> = [
    { value: 'standard', label: 'Standard' },
    { value: 'high', label: 'High' },
    { value: 'autopilot', label: 'Autopilot' },
  ];
  const normalizeAutonomyMode = (raw?: string): AutonomyMode => {
    const low = String(raw ?? '').trim().toLowerCase();
    return low === 'high' || low === 'high_autonomy' ? 'high' : (low === 'autopilot' || low === 'full' || low === 'autonomous' ? 'autopilot' : 'standard');
  };

  type PolicyItem = DevInspectorData['autonomy']['approval_policies'][number] & {
    label?: string;
    detail?: string;
    configurable?: boolean;
    allowed?: boolean;
  };

  let { taskId, initialData = null }: { taskId: number; initialData?: DevInspectorData | null } = $props();
  let data = $state<DevInspectorData | null>(null), loading = $state(false), error = $state('');

  $effect(() => {
    if (initialData && initialData.task_id === taskId) { data = initialData; return; }
    let active = true; loading = true; error = '';
    fetchTaskInspector(taskId)
      .then((r) => { if (active) data = r; })
      .catch((e) => { if (active) error = e instanceof Error ? e.message : 'Failed to load inspector.'; })
      .finally(() => { if (active) loading = false; });
    return () => { active = false; };
  });

  const activeMode = $derived<AutonomyMode>(normalizeAutonomyMode(data?.autonomy?.autonomy_mode));
  const policies = $derived<PolicyItem[]>((data?.autonomy?.approval_policies ?? []) as PolicyItem[]);
  const isAllowed = (p: PolicyItem): boolean => Boolean(p.allow ?? p.allowed);

  async function setMode(mode: AutonomyMode): Promise<void> {
    if (!data) return;
    data = { ...data, autonomy: { ...data.autonomy, autonomy_mode: mode } };
    try { await setAutonomyMode(mode); } catch {}
  }

  async function setPol(tool: string, action: string, allow: boolean): Promise<void> {
    if (!data) return;
    data = {
      ...data,
      autonomy: {
        ...data.autonomy,
        approval_policies: policies.map((p) => (p.tool === tool && p.action === action ? { ...p, allow, allowed: allow } : p)),
      },
    };
    try { await setApprovalPolicy(tool, action, allow); } catch {}
  }
</script>

<div class="rp-scroll insp-wrap" data-dev-inspector={taskId}>
  {#if loading && !data}
    <div class="muted">Loading inspector…</div>
  {:else if error}
    <div class="diff-del">{error}</div>
  {:else if data}
    <section>
      <h3 class="sec-h insp-h">Context Window</h3>
      <div class="flat-list tabular">
        <div class="flat-row"><span class="muted">Total tokens</span><span>{data.token_usage?.total ?? 0}</span></div>
        <div class="flat-row"><span class="muted">Input / Cached / Output</span><span>{data.token_usage?.input ?? 0} / {data.token_usage?.cached ?? 0} / {data.token_usage?.output ?? 0}</span></div>
        <div class="flat-row"><span class="muted">Brief estimate</span><span>{data.token_usage?.brief_tokens ?? data.context_brief?.token_estimate ?? 0}</span></div>
      </div>
      {#if data.context_brief?.brief || data.context_brief?.text}
        <pre class="step-out">{data.context_brief.brief ?? data.context_brief.text}</pre>
      {/if}
    </section>

    <section>
      <h3 class="sec-h insp-h">Hooks & Guards</h3>
      <div class="flat-list">
        {#each data.guards as g (g.id)}
          <div class="flat-row">
            <span class="trunc">{g.label}{#if g.detail}<span class="muted"> — {g.detail}</span>{/if}</span>
            <span class={['pill', g.status === 'passed' && 'good', g.status === 'blocked' && 'alert']}>{g.status}</span>
          </div>
        {:else}
          <div class="muted insp-empty">No hooks or guards recorded.</div>
        {/each}
      </div>
    </section>

    <section>
      <h3 class="sec-h insp-h">Routing & Failover</h3>
      <div class="flat-list">
        <div class="flat-row">
          <span class="muted">Active model</span>
          <span>{data.routing.provider} / {data.routing.model}{data.routing.effort ? ` (${data.routing.effort})` : ''}</span>
        </div>
        {#if data.routing.reason}
          <div class="flat-row"><span class="muted">Reason</span><span>{data.routing.reason}</span></div>
        {/if}
        {#each data.routing.fallbacks ?? [] as fb, i (i)}
          <div class="flat-row"><span class="diff-del">{fb.message}</span></div>
        {/each}
      </div>
    </section>

    <section>
      <h3 class="sec-h insp-h">Autonomy Policy</h3>
      <div class="insp-modes" role="group" aria-label="Autonomy level">
        {#each AUTONOMY_MODES as m (m.value)}
          <button
            type="button"
            class={['btn', activeMode === m.value && 'primary']}
            data-autonomy-mode={m.value}
            aria-pressed={activeMode === m.value}
            onclick={() => void setMode(m.value)}
          >{m.label}</button>
        {/each}
      </div>
      <div class="flat-list">
        {#each policies as p (`${p.tool}:${p.action}`)}
          {#if p.configurable === false}
            <div class="flat-row">
              <span class="trunc">{p.label || `${p.tool} ${p.action}`}</span>
              <span class="pill">Always asks</span>
            </div>
          {:else}
            <button type="button" class="flat-row" onclick={() => void setPol(p.tool, p.action, !isAllowed(p))}>
              <span class="trunc">{p.label || `${p.tool} ${p.action}`}</span>
              <span class={['pill', isAllowed(p) && 'good']}>{isAllowed(p) ? 'Auto-allow' : 'Ask first'}</span>
            </button>
          {/if}
        {/each}
      </div>
    </section>
  {/if}
</div>

<style>
  .insp-wrap { display: flex; flex-direction: column; gap: 14px; }
  .insp-h { margin-bottom: 6px; }
  .insp-empty { padding: 6px 0; }
  .insp-modes { display: flex; gap: 6px; margin-bottom: 8px; flex-wrap: wrap; }
</style>
