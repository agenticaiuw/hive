<script lang="ts">
  import { fetchTaskInspector, setApprovalPolicy, setAutonomyMode } from '../../lib/api/client.js';
  import type { DevInspectorData } from '../../lib/types/hive.js';
  let { taskId, initialData = null }: { taskId: number; initialData?: DevInspectorData | null } = $props();
  let data = $state<DevInspectorData | null>(null), loading = $state(false), error = $state('');
  const MODES = ['ask', 'balanced', 'autonomous'] as const;
  $effect(() => {
    if (initialData && initialData.task_id === taskId) { data = initialData; return; }
    let active = true; loading = true; error = '';
    fetchTaskInspector(taskId).then((r) => { if (active) data = r; }).catch((e) => { if (active) error = e instanceof Error ? e.message : 'Failed to load inspector.'; }).finally(() => { if (active) loading = false; });
    return () => { active = false; };
  });
  async function setMode(mode: string): Promise<void> { if (!data) return; data = { ...data, autonomy: { ...data.autonomy, autonomy_mode: mode } }; try { await setAutonomyMode(mode); } catch {} }
  async function setPol(tool: string, action: string, allow: boolean): Promise<void> { if (!data) return; data = { ...data, autonomy: { ...data.autonomy, approval_policies: data.autonomy.approval_policies.map((p) => (p.tool === tool && p.action === action ? { ...p, allow } : p)) } }; try { await setApprovalPolicy(tool, action, allow); } catch {} }
</script>
<div class="rp-scroll" data-dev-inspector={taskId} style="display:flex;flex-direction:column;gap:14px">
  {#if loading && !data}<div class="muted">Loading inspector…</div>
  {:else if error}<div class="diff-del">{error}</div>
  {:else if data}
    <section><h3 class="sec-h" style="margin-bottom:6px">Context Window</h3><div class="flat-list tabular">
      <div class="flat-row"><span class="muted">Total tokens</span><span>{data.token_usage?.total ?? 0}</span></div>
      <div class="flat-row"><span class="muted">Input / Cached / Output</span><span>{data.token_usage?.input ?? 0} / {data.token_usage?.cached ?? 0} / {data.token_usage?.output ?? 0}</span></div>
      <div class="flat-row"><span class="muted">Brief estimate</span><span>{data.token_usage?.brief_tokens ?? data.context_brief?.token_estimate ?? 0}</span></div>
    </div>{#if data.context_brief?.brief || data.context_brief?.text}<pre class="step-out">{data.context_brief.brief ?? data.context_brief.text}</pre>{/if}</section>
    <section><h3 class="sec-h" style="margin-bottom:6px">Hooks & Guards</h3><div class="flat-list">
      {#each data.guards as g (g.id)}<div class="flat-row"><span class="trunc">{g.label}{#if g.detail}<span class="muted"> — {g.detail}</span>{/if}</span><span class={['pill', g.status === 'passed' && 'good', g.status === 'blocked' && 'alert']}>{g.status}</span></div>
      {:else}<div class="muted" style="padding:6px 0">No hooks or guards recorded.</div>{/each}
    </div></section>
    <section><h3 class="sec-h" style="margin-bottom:6px">Routing & Failover</h3><div class="flat-list">
      <div class="flat-row"><span class="muted">Active model</span><span>{data.routing.provider} / {data.routing.model}{data.routing.effort ? ` (${data.routing.effort})` : ''}</span></div>
      {#if data.routing.reason}<div class="flat-row"><span class="muted">Reason</span><span>{data.routing.reason}</span></div>{/if}
      {#each data.routing.fallbacks ?? [] as fb, i (i)}<div class="flat-row"><span class="diff-del">{fb.message}</span></div>{/each}
    </div></section>
    <section><h3 class="sec-h" style="margin-bottom:6px">Autonomy Policy</h3>
      <div style="display:flex;gap:6px;margin-bottom:8px">{#each MODES as m (m)}<button type="button" class={['btn', data.autonomy.autonomy_mode === m && 'primary']} onclick={() => setMode(m)}>{m}</button>{/each}</div>
      <div class="flat-list">{#each data.autonomy.approval_policies as p (`${p.tool}:${p.action}`)}<button type="button" class="flat-row" onclick={() => setPol(p.tool, p.action, !p.allow)}><span>{p.tool} {p.action}</span><span class={['pill', p.allow && 'good']}>{p.allow ? 'Auto-allow' : 'Ask'}</span></button>{/each}</div>
    </section>
  {/if}
</div>
