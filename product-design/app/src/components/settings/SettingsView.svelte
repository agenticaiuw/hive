<script lang="ts">
  import { confirmRuleProposal, deleteRule, dismissRuleProposal, dryRunRuleProposal, fetchActiveRules, fetchAutonomy, fetchProposedRules, fetchRuleTriage, resolveTriageCluster, setAutonomyMode, updateRule } from '../../lib/api/client.js';
  import type { ActiveRuleItem, ProposedRule, SettingsTab, TriageCluster } from '../../lib/types/hive.js';
  const AUTONOMY_MODES = [{ value: 'standard', label: 'Standard' }, { value: 'high', label: 'High' }, { value: 'autopilot', label: 'Autopilot' }] as const;
  const normMode = (raw?: string): string => { const l = String(raw || '').toLowerCase(); return l === 'high' ? 'high' : (l === 'autopilot' || l === 'full' || l === 'autonomous' ? 'autopilot' : 'standard'); };
  let { tab, focus = '', devMode, ontab, ondevmode }: { tab: SettingsTab; focus?: string; devMode: boolean; ontab: (t: SettingsTab) => void; ondevmode: (n: boolean) => void } = $props();
  let autonomy = $state('standard'), proposals = $state<ProposedRule[]>([]), clusters = $state<TriageCluster[]>([]), rules = $state<ActiveRuleItem[]>([]), dryRuns = $state<Record<number, string>>({});
  let editingId = $state<number | null>(null), editText = $state(''), editScope = $state(''), saving = $state(false), editErr = $state(''), autoFocusedKey = $state('');
  const focusedRuleId = $derived.by(() => { const m = String(focus || '').trim().match(/^(?:ru?|rule):(\d+)$/i); return m ? Number(m[1]) : 0; });
  $effect(() => {
    (async () => {
      try {
        if (tab === 'general') autonomy = normMode((await fetchAutonomy()).autonomy_mode);
        else if (tab === 'proposals') { const [p, tr] = await Promise.all([fetchProposedRules(), fetchRuleTriage()]); proposals = p; clusters = tr.clusters ?? []; }
        else rules = await fetchActiveRules();
      } catch {}
    })();
  });
  const startEdit = (r: ActiveRuleItem): void => { editingId = r.id; editText = r.text; editScope = r.scope || ''; editErr = ''; };
  const cancelEdit = (): void => { editingId = null; editErr = ''; };
  const saveEdit = async (id: number): Promise<void> => {
    const text = editText.trim(), scope = editScope.trim();
    if (!text || saving) return;
    saving = true; editErr = '';
    try { await updateRule(id, { text, scope }); rules = rules.map((r) => (r.id === id ? { ...r, text, scope } : r)); editingId = null; }
    catch (e) { editErr = e instanceof Error ? e.message : 'Could not save rule.'; }
    finally { saving = false; }
  };
  $effect(() => {
    if (tab !== 'rules' || !focusedRuleId || autoFocusedKey === focus) return;
    const hit = rules.find((r) => r.id === focusedRuleId);
    if (hit) { autoFocusedKey = focus; startEdit(hit); }
  });
  const setMode = async (m: string): Promise<void> => { autonomy = m; try { await setAutonomyMode(m); } catch {} };
  const dryRun = async (id: number): Promise<void> => { try { const r = await dryRunRuleProposal(id); dryRuns = { ...dryRuns, [id]: r.summary || (r.clean ? 'No conflicts found.' : `${r.false_positive_count ?? 0} matches`) }; } catch {} };
  const confirmProp = async (id: number): Promise<void> => { await confirmRuleProposal(id); proposals = proposals.filter((p) => p.id !== id); };
  const dismissProp = async (id: number): Promise<void> => { await dismissRuleProposal(id); proposals = proposals.filter((p) => p.id !== id); };
  const resolveCl = async (c: TriageCluster, action: 'merge' | 'narrow' | 'keep' | 'archive'): Promise<void> => { await resolveTriageCluster({ cluster_id: c.id, action, member_ids: c.items.map((i) => i.id), merged_text: c.merged_text, scope: c.proposed_scope, entity_kind: c.entity_kind }); clusters = clusters.filter((x) => x.id !== c.id); };
  const removeRule = async (id: number): Promise<void> => { await deleteRule(id); if (editingId === id) editingId = null; rules = rules.filter((r) => r.id !== id); };
</script>
<div class="col-wrap" data-view="settings">
  <div class="tab-strip" role="tablist" aria-label="Settings sections">
    <button type="button" role="tab" class={['tab-btn', tab === 'general' && 'active']} aria-selected={tab === 'general'} onclick={() => ontab('general')}>General</button>
    <button type="button" role="tab" class={['tab-btn', tab === 'proposals' && 'active']} aria-selected={tab === 'proposals'} onclick={() => ontab('proposals')}>Proposed Rules & Triage</button>
    <button type="button" role="tab" class={['tab-btn', tab === 'rules' && 'active']} aria-selected={tab === 'rules'} onclick={() => ontab('rules')}>Rules & Memories</button>
  </div>
  {#if tab === 'general'}
    <section class="flat-list">
      <div class="flat-row"><span>Developer Mode</span><button type="button" class={['btn', devMode && 'primary']} data-dev-mode-toggle="1" aria-pressed={devMode} onclick={() => ondevmode(!devMode)}>{devMode ? 'Enabled' : 'Disabled'}</button></div>
      <div class="flat-row"><span>Autonomy Mode</span><div style="display:flex;gap:6px">{#each AUTONOMY_MODES as m (m.value)}<button type="button" class={['btn', autonomy === m.value && 'primary']} data-autonomy-mode={m.value} onclick={() => setMode(m.value)}>{m.label}</button>{/each}</div></div>
    </section>
  {:else if tab === 'proposals'}
    <section><h2 class="sec-h" style="margin-bottom:8px">Proposed Rules</h2><div class="flat-list">
      {#each proposals as p (p.id)}
        <div class="flat-row" style="flex-direction:column;align-items:stretch;gap:8px" data-proposed-rule={p.id}>
          <div style="display:flex;justify-content:space-between;gap:8px"><span>{p.text}</span><span class="pill">{p.scope || 'Global'}</span></div>
          {#if dryRuns[p.id] || p.dry_run?.summary}<div class="muted">{dryRuns[p.id] ?? p.dry_run?.summary}</div>{/if}
          <div style="display:flex;gap:6px"><button type="button" class="btn primary" onclick={() => confirmProp(p.id)}>Confirm rule</button><button type="button" class="btn" onclick={() => dryRun(p.id)}>Dry run</button><button type="button" class="btn ghost" onclick={() => dismissProp(p.id)}>Dismiss</button></div>
        </div>
      {:else}<div class="muted" style="padding:10px 0">No proposed rules awaiting review.</div>{/each}
    </div></section>
    <section><h2 class="sec-h" style="margin-bottom:8px">Rule & Memory Triage</h2><div class="flat-list">
      {#each clusters as c (c.id)}
        <div class="flat-row" style="flex-direction:column;align-items:stretch;gap:8px" data-triage-cluster={c.id}>
          <div style="display:flex;justify-content:space-between;gap:8px"><span style="font-weight:500">{c.title}</span><span class="pill">{c.reason}</span></div>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            {#if c.recommended_action === 'narrow_scope'}<button type="button" class="btn primary" onclick={() => resolveCl(c, 'narrow')}>Narrow scope</button>{:else}<button type="button" class="btn primary" onclick={() => resolveCl(c, 'merge')}>Merge duplicates</button>{/if}
            <button type="button" class="btn" onclick={() => resolveCl(c, 'keep')}>Keep all</button><button type="button" class="btn ghost" onclick={() => resolveCl(c, 'archive')}>Archive</button>
          </div>
        </div>
      {:else}<div class="muted" style="padding:10px 0">No triage clusters right now.</div>{/each}
    </div></section>
  {:else}
    <section class="flat-list">
      {#each rules as r (r.id)}
        {#if editingId === r.id}
          <div class={['flat-row', focusedRuleId === r.id && 'is-hit']} style="flex-direction:column;align-items:stretch;gap:8px" data-active-rule={r.id} data-editing-rule={r.id}>
            <div style="display:flex;justify-content:space-between;align-items:center;gap:8px"><span class="muted">Edit Rule R{r.id}</span></div>
            <textarea rows={3} data-rule-edit-text={r.id} bind:value={editText} placeholder="Rule wording" style="width:100%;padding:8px 10px;border-radius:var(--r-control);background:var(--surface);border:1px solid var(--line);resize:vertical"></textarea>
            <input type="text" data-rule-edit-scope={r.id} bind:value={editScope} placeholder="Scope (blank = global)" style="width:100%;padding:7px 10px;border-radius:var(--r-control);background:var(--surface);border:1px solid var(--line)" />
            {#if editErr}<div style="font-size:var(--t-meta);color:var(--alert)">{editErr}</div>{/if}
            <div style="display:flex;gap:6px"><button type="button" class="btn primary" data-rule-save={r.id} disabled={saving || !editText.trim()} onclick={() => void saveEdit(r.id)}>{saving ? 'Saving…' : 'Save'}</button><button type="button" class="btn" data-rule-cancel={r.id} disabled={saving} onclick={cancelEdit}>Cancel</button></div>
          </div>
        {:else}
          <div class={['flat-row', focusedRuleId === r.id && 'is-hit']} data-active-rule={r.id}><span class="trunc">{r.text}</span><span class="row-end"><span class="pill">{r.scope || 'Global'}</span><button type="button" class="btn" data-rule-edit={r.id} onclick={() => startEdit(r)}>Edit</button><button type="button" class="btn ghost" onclick={() => removeRule(r.id)}>Remove rule</button></span></div>
        {/if}
      {:else}<div class="muted" style="padding:10px 0">No active rules saved.</div>{/each}
    </section>
  {/if}
</div>