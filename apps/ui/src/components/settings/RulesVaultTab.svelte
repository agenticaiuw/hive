<script lang="ts">
  import { confirmRuleProposal, deleteRule, dismissRuleProposal, dryRunRuleProposal, fetchActiveRules, fetchProposedRules, fetchRuleTriage, resolveTriageCluster, updateRule } from '../../lib/api/client.js';
  import { addVaultEntry, deleteVaultEntry, fetchVaultEntries, formatScopeLabel, scrollSettingsFocus, type VaultEntry } from '../../lib/api/settings-api.js';
  import { hiveNative } from '../../lib/bridge.js';
  import type { ActiveRuleItem, ProposedRule, TriageCluster } from '../../lib/types/hive.js';
  import ChevronIcon from '../shared/ChevronIcon.svelte';
  import DesignTab from './DesignTab.svelte';
  type RuleProposal = ProposedRule & { source_kind?: string; origin?: { source?: string } };
  let { focus = '', devMode = false, showProposalsFirst = false, showDesignOpen = false }: { focus?: string; devMode?: boolean; showProposalsFirst?: boolean; showDesignOpen?: boolean } = $props();
  let rules = $state<ActiveRuleItem[]>([]), proposals = $state<RuleProposal[]>([]), clusters = $state<TriageCluster[]>([]), dryRuns = $state<Record<number, { text: string; clean: boolean }>>({});
  let ruleQuery = $state(''), scopeFilter = $state('all'), openPropId = $state<number | null>(null), openClusterId = $state<string | null>(null);
  let editingId = $state<number | null>(null), editText = $state(''), editScope = $state(''), saving = $state(false), editErr = $state(''), autoFocusedKey = $state('');
  let vault = $state<VaultEntry[]>([]), vaultLoaded = $state(false), vaultQuery = $state(''), addingLogin = $state(false), site = $state(''), username = $state(''), password = $state('');
  let expandedVault = $state(''), copiedUser = $state(''), autoVaultKey = $state(''), vaultOpen = $state(false);
  let designOpen = $state(false), autoDesignKey = $state('');
  const normDomain = (r: string): string => String(r || '').trim().toLowerCase().replace(/^https?:\/\//, '').replace(/^www\./, '').replace(/[/?#].*$/, '').replace(/\/+$/, '');
  const vKey = (v: VaultEntry, i: number): string => `${v.id ?? ''}:${v.site}:${v.username ?? ''}:${i}`;
  const matchesVault = (v: VaultEntry, d: string): boolean => Boolean(d) && [v.site, v.url, v.label].filter(Boolean).map((x) => normDomain(String(x))).some((h) => h && (h === d || h.includes(d) || d.endsWith(`.${h}`)));
  const isBugClassProp = (p: RuleProposal): boolean => String(p.source_kind || p.origin?.source || '').trim().toLowerCase() === 'bug_class';
  const focusedRuleId = $derived.by(() => { const m = String(focus || '').trim().match(/^(?:ru?|rule):(\d+)$/i); return m ? Number(m[1]) : 0; });
  const focusedVaultDomain = $derived.by(() => { const m = String(focus || '').trim().match(/^(?:vault|v):(.+)$/i); return m?.[1] ? normDomain(m[1]) : ''; });
  const visibleProposals = $derived(devMode ? proposals : proposals.filter((p) => !isBugClassProp(p)));
  const scopeChips = $derived.by(() => {
    const map = new Map<string, string>();
    for (const r of rules) { const info = formatScopeLabel(r.scope); if (info.key !== 'global' && !map.has(info.key)) map.set(info.key, info.label); }
    return [{ key: 'all', label: 'All' }, { key: 'global', label: 'Global' }, ...[...map.entries()].sort(([, a], [, b]) => a.localeCompare(b)).map(([key, label]) => ({ key, label }))];
  });
  const filteredRules = $derived.by(() => {
    const q = ruleQuery.trim().toLowerCase();
    return rules.filter((r) => { const info = formatScopeLabel(r.scope); return (scopeFilter === 'all' || info.key === scopeFilter) && (!q || `${r.text} ${r.scope || ''} ${info.label}`.toLowerCase().includes(q)); });
  });
  const filteredVault = $derived.by(() => { const q = vaultQuery.trim().toLowerCase(); return q ? vault.filter((v) => `${v.site} ${v.url || ''} ${v.username || ''} ${v.label || ''}`.toLowerCase().includes(q)) : vault; });
  const vaultRows = $derived(filteredVault.map((v, i) => { const k = vKey(v, i); return { v, k, hit: matchesVault(v, focusedVaultDomain), open: expandedVault === k }; }));
  $effect(() => {
    void fetchActiveRules().then((r) => { rules = Array.isArray(r) ? r : []; }).catch(() => {});
    void fetchProposedRules().then((p) => { proposals = Array.isArray(p) ? (p as RuleProposal[]) : []; }).catch(() => {});
    void fetchRuleTriage().then((t) => { clusters = Array.isArray(t?.clusters) ? t.clusters : []; }).catch(() => {});
    void fetchVaultEntries().then((v) => { vault = Array.isArray(v) ? v : []; }).catch(() => {}).finally(() => { vaultLoaded = true; });
  });
  const proposalNote = (p: RuleProposal): string => {
    const manual = dryRuns[p.id];
    if (devMode) return manual?.text ?? p.dry_run?.summary ?? '';
    if (manual) return manual.clean ? 'No conflicts found.' : 'Potential conflicts found.';
    return p.dry_run && (p.dry_run.clean === false || (p.dry_run.false_positive_count ?? 0) > 0) ? 'Potential conflicts found.' : '';
  };
  const startEdit = (r: ActiveRuleItem): void => { addingLogin = false; editingId = r.id; editText = r.text; editScope = r.scope || ''; editErr = ''; };
  const cancelEdit = (): void => { editingId = null; editErr = ''; };
  const saveEdit = async (id: number): Promise<void> => {
    const text = editText.trim(), scope = editScope.trim(); if (!text || saving) return;
    saving = true; editErr = '';
    try { await updateRule(id, { text, scope }); rules = rules.map((r) => (r.id === id ? { ...r, text, scope } : r)); editingId = null; }
    catch (e) { editErr = e instanceof Error ? e.message : 'Could not save rule.'; } finally { saving = false; }
  };
  $effect(() => { if (!focusedRuleId || autoFocusedKey === focus) return; const hit = rules.find((r) => r.id === focusedRuleId); if (hit) { autoFocusedKey = focus; scopeFilter = 'all'; ruleQuery = ''; startEdit(hit); scrollSettingsFocus('data-active-rule', String(hit.id)); } });
  $effect(() => {
    if (!focusedVaultDomain || !vaultLoaded || autoVaultKey === focus) return;
    autoVaultKey = focus; vaultOpen = true;
    const hitIdx = vault.findIndex((v) => matchesVault(v, focusedVaultDomain));
    if (hitIdx >= 0) { vaultQuery = ''; addingLogin = false; expandedVault = vKey(vault[hitIdx]!, hitIdx); scrollSettingsFocus('data-vault-row', vault[hitIdx]!.site); }
    else { editingId = null; site = focusedVaultDomain; username = ''; password = ''; addingLogin = true; scrollSettingsFocus('data-vault-form', '1'); }
  });
  $effect(() => {
    if (!showDesignOpen) return;
    const key = `design:${focus}`;
    if (autoDesignKey === key) return;
    autoDesignKey = key; designOpen = true;
    scrollSettingsFocus('data-rules-design-section', '1');
  });
  const dryRun = async (id: number): Promise<void> => { try { const r = await dryRunRuleProposal(id), clean = r.clean !== false && (r.false_positive_count ?? 0) === 0; dryRuns = { ...dryRuns, [id]: { text: r.summary || (clean ? 'No conflicts found.' : `${r.false_positive_count ?? 0} matches`), clean } }; } catch {} };
  const confirmProp = async (id: number): Promise<void> => { await confirmRuleProposal(id); if (openPropId === id) openPropId = null; proposals = proposals.filter((p) => p.id !== id); };
  const dismissProp = async (id: number): Promise<void> => { await dismissRuleProposal(id); if (openPropId === id) openPropId = null; proposals = proposals.filter((p) => p.id !== id); };
  const resolveCl = async (c: TriageCluster, action: 'merge' | 'narrow' | 'keep' | 'archive'): Promise<void> => { await resolveTriageCluster({ cluster_id: c.id, action, member_ids: c.items.map((i) => i.id), merged_text: c.merged_text, scope: c.proposed_scope, entity_kind: c.entity_kind }); if (openClusterId === c.id) openClusterId = null; clusters = clusters.filter((x) => x.id !== c.id); };
  const removeRule = async (id: number): Promise<void> => { await deleteRule(id); if (editingId === id) editingId = null; rules = rules.filter((r) => r.id !== id); };
  const saveLogin = async (): Promise<void> => { if (!site.trim() || !password) return; await addVaultEntry({ site: site.trim(), username: username.trim(), password }); site = ''; username = ''; password = ''; addingLogin = false; vault = await fetchVaultEntries().catch(() => vault); };
  const removeLogin = async (v: VaultEntry): Promise<void> => { await deleteVaultEntry(v); vault = vault.filter((x) => !(x.site === v.site && (x.username || '') === (v.username || '') && x.id === v.id)); };
  const prefillUpdate = (v: VaultEntry): void => { editingId = null; site = v.site || normDomain(v.url || ''); username = v.username || ''; password = ''; addingLogin = true; scrollSettingsFocus('data-vault-form', '1'); };
  const copyUser = (u: string): void => { if (!u) return; void hiveNative.clipboard.writeText(u); copiedUser = u; setTimeout(() => { if (copiedUser === u) copiedUser = ''; }, 1400); };
  const showVault = $derived(vaultOpen || addingLogin || vault.length > 0 || Boolean(focusedVaultDomain));
  const isGlobal = (sc?: string): boolean => formatScopeLabel(sc).key === 'global';
</script>
{#if showProposalsFirst || visibleProposals.length > 0 || clusters.length > 0}
  <section class="rv-sec" data-proposals-section="1"><h2 class="sec-h">Proposed Rules &amp; Triage</h2><div class="flat-list">
    {#each visibleProposals as p (p.id)}<div class="flat-row stack rv-click" data-proposed-rule={p.id}><button type="button" class="rv-hit" aria-expanded={openPropId === p.id} onclick={() => { openPropId = openPropId === p.id ? null : p.id; }}><div class="rv-text"><span>{p.text}</span>{#if !isGlobal(p.scope)}<span class="rv-scope">{formatScopeLabel(p.scope).label}</span>{/if}{#if proposalNote(p)}<span class="muted">{proposalNote(p)}</span>{/if}</div></button>{#if openPropId === p.id}<div class="seg rv-acts" data-proposed-actions={p.id}><button type="button" class="btn ghost" onclick={() => void confirmProp(p.id)}>Confirm rule</button><button type="button" class="btn ghost" onclick={() => void dryRun(p.id)}>Dry run</button><button type="button" class="btn ghost" onclick={() => void dismissProp(p.id)}>Dismiss</button></div>{/if}</div>{/each}
    {#each clusters as c (c.id)}<div class="flat-row stack rv-click" data-triage-cluster={c.id}><button type="button" class="rv-hit" aria-expanded={openClusterId === c.id} onclick={() => { openClusterId = openClusterId === c.id ? null : c.id; }}><div class="rv-text"><span class="row-title">{c.title}</span><span class="rv-scope">{c.reason}</span></div></button>{#if openClusterId === c.id}<div class="seg rv-acts" data-triage-actions={c.id}><button type="button" class="btn ghost" onclick={() => void resolveCl(c, c.recommended_action === 'narrow_scope' ? 'narrow' : 'merge')}>{c.recommended_action === 'narrow_scope' ? 'Narrow scope' : 'Merge duplicates'}</button><button type="button" class="btn ghost" onclick={() => void resolveCl(c, 'keep')}>Keep all</button><button type="button" class="btn ghost" onclick={() => void resolveCl(c, 'archive')}>Archive</button></div>{/if}</div>{/each}
  </div></section>
{/if}
<section class="rv-sec" data-rules-section="1">
  <h2 class="sec-h">Active Rules</h2>
  <div class="rv-ctl"><input type="search" class="in-field rv-search" data-rules-search="1" placeholder="Search rules..." aria-label="Search rules" bind:value={ruleQuery} /><div class="rv-chips" role="group" aria-label="Filter rules by scope">{#each scopeChips as chip (chip.key)}<button type="button" class={['rv-chip', scopeFilter === chip.key && 'is-on']} data-rules-scope-chip={chip.key} aria-pressed={scopeFilter === chip.key} onclick={() => { scopeFilter = chip.key; }}>{chip.label}</button>{/each}</div></div>
  <div class="flat-list">
  {#each filteredRules as r (r.id)}
    {#if editingId === r.id}
      <div class={['flat-row', 'stack', focusedRuleId === r.id && 'is-hit']} data-active-rule={r.id} data-editing-rule={r.id}>
        <div class="bar-row"><span class="muted">Edit rule</span>{#if devMode}<span class="faint tabular">R{r.id}</span>{/if}</div>
        <div class="field-col"><label class="field-lbl" for={`rule-text-${r.id}`}>Rule</label><textarea id={`rule-text-${r.id}`} rows={3} class="in-field" data-rule-edit-text={r.id} bind:value={editText} placeholder="Rule wording"></textarea></div>
        <div class="field-col"><label class="field-lbl" for={`rule-scope-${r.id}`}>Applies to</label><input id={`rule-scope-${r.id}`} type="text" class="in-field" data-rule-edit-scope={r.id} bind:value={editScope} placeholder="Blank for Global" /></div>
        {#if editErr}<div class="err-msg">{editErr}</div>{/if}
        <div class="bar-row"><div class="seg"><button type="button" class="btn primary" data-rule-save={r.id} disabled={saving || !editText.trim()} onclick={() => void saveEdit(r.id)}>{saving ? 'Saving...' : 'Save'}</button><button type="button" class="btn ghost" data-rule-cancel={r.id} disabled={saving} onclick={cancelEdit}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-rule-remove={r.id} disabled={saving} onclick={() => void removeRule(r.id)}>Remove rule</button></div>
      </div>
    {:else}
      <div class={['flat-row', 'rv-click', focusedRuleId === r.id && 'is-hit']} data-active-rule={r.id}><button type="button" class="rv-hit" data-rule-edit={r.id} onclick={() => startEdit(r)}><span class="rv-text">{r.text}</span>{#if devMode || !isGlobal(r.scope)}<span class="row-end">{#if devMode}<span class="faint tabular">R{r.id}</span>{/if}{#if !isGlobal(r.scope)}<span class="rv-scope">{formatScopeLabel(r.scope).label}</span>{/if}</span>{/if}</button></div>
    {/if}
  {:else}<div class="muted pad">{rules.length > 0 ? 'No rules match this filter.' : 'No active rules saved.'}</div>{/each}
  </div>
</section>
<section class="rv-sec rv-design-sec" data-rules-design-section="1">
  <button type="button" class="design-tog" aria-expanded={designOpen} data-rules-design-toggle="1" onclick={() => { designOpen = !designOpen; }}><ChevronIcon size={12} rotated={designOpen} /><span class="sec-h">Design preferences</span></button>
  {#if designOpen}<div class="design-body"><DesignTab {devMode} /></div>{/if}
</section>
<section class="rv-sec rv-design-sec" data-vault-section="1">
  <div class="bar-row"><button type="button" class="design-tog" aria-expanded={showVault} onclick={() => { vaultOpen = !showVault; }}><ChevronIcon size={12} rotated={showVault} /><h2 class="sec-h">Saved Logins</h2></button><button type="button" class="btn ghost" data-vault-add-toggle="1" onclick={() => { addingLogin = !addingLogin; if (addingLogin) { editingId = null; vaultOpen = true; } }}>{addingLogin ? 'Cancel' : 'Add login'}</button></div>
  {#if showVault}
    <div class="flat-list">
      {#if addingLogin}<div class="flat-row stack" data-vault-form="1"><div class="v-grid"><div class="field-col"><label class="field-lbl" for="vault-site-in">Website</label><input id="vault-site-in" type="text" class="in-field" placeholder="example.com" data-vault-site="1" bind:value={site} /></div><div class="field-col"><label class="field-lbl" for="vault-user-in">Username or email</label><input id="vault-user-in" type="text" class="in-field" placeholder="name@example.com" data-vault-user="1" bind:value={username} /></div></div><div class="v-grid"><div class="field-col"><label class="field-lbl" for="vault-pass-in">Password</label><input id="vault-pass-in" type="password" class="in-field" placeholder="Password" data-vault-pass="1" bind:value={password} /></div><div class="v-save-col"><button type="button" class="btn primary" data-vault-save="1" disabled={!site.trim() || !password} onclick={() => void saveLogin()}>Save login</button></div></div></div>{/if}
      {#if vault.length > 0}<div class="flat-row"><input type="search" class="in-field" placeholder="Filter saved logins..." aria-label="Filter saved logins" bind:value={vaultQuery} /></div>{/if}
      {#each vaultRows as { v, k, hit, open } (k)}
        <div class={['flat-row', 'stack', hit && 'is-hit']} data-vault-row={v.site}>
          <div class="bar-row"><button type="button" class="v-tog" aria-expanded={open} data-vault-toggle={v.site} onclick={() => { expandedVault = open ? '' : k; }}><ChevronIcon size={12} rotated={open} /><span class="row-title">{v.site || v.label}</span></button><span class="muted">{v.username || v.last4 || ''}</span></div>
          {#if open}<div class="seg v-acts" data-vault-actions={v.site}>{#if v.url && v.url !== v.site}<span class="muted trunc">{v.url}</span>{/if}{#if v.username}<button type="button" class="btn ghost" data-vault-copy-user={v.site} onclick={() => copyUser(v.username!)}>{copiedUser === v.username ? 'Copied username' : 'Copy username'}</button>{/if}<button type="button" class="btn ghost" data-vault-update={v.site} onclick={() => prefillUpdate(v)}>Update password</button><button type="button" class="btn ghost del-btn" data-vault-delete={v.site} onclick={() => void removeLogin(v)}>Remove login</button></div>{/if}
        </div>
      {:else}<div class="muted pad">No saved logins yet.</div>{/each}
    </div>
  {/if}
</section>
<style>
  .rv-sec{display:flex;flex-direction:column;gap:8px} .rv-ctl{display:flex;align-items:center;gap:10px;flex-wrap:wrap} .rv-search{flex:1;min-width:180px}
  .rv-chips{display:flex;align-items:center;gap:4px;flex-wrap:wrap} .rv-chip{padding:4px 8px;border-radius:var(--r-control);font-size:var(--t-meta);color:var(--muted);cursor:pointer} .rv-chip:hover{color:var(--text)} .rv-chip.is-on{background:var(--surface-2);color:var(--text)}
  .rv-click{padding:0;gap:0} .rv-hit{width:100%;display:flex;align-items:flex-start;justify-content:space-between;gap:12px;padding:10px 4px;text-align:left} .rv-acts{padding:0 4px 10px}
  .rv-text{display:flex;flex-direction:column;gap:2px;flex:1;min-width:0;line-height:1.45;overflow-wrap:break-word} .rv-scope{font-size:var(--t-meta);color:var(--muted)}
  .stack{flex-direction:column;align-items:stretch;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .field-col{display:flex;flex-direction:column;gap:4px} .field-lbl{font-size:var(--t-meta);color:var(--muted)}
  .v-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px} .v-save-col{display:flex;align-items:flex-end}
  .err-msg,.del-btn:hover{color:var(--alert)} .err-msg{font-size:var(--t-meta)} .pad{padding:8px 4px}
  .v-tog{display:inline-flex;align-items:center;gap:6px;min-width:0;text-align:left} .v-acts{padding-left:18px}
  .rv-design-sec{padding-top:12px} .design-tog{display:inline-flex;align-items:center;gap:6px;align-self:flex-start;padding:2px 0;text-align:left;cursor:pointer} .design-tog .sec-h{color:var(--muted)} .design-tog:hover .sec-h{color:var(--text)} .design-body{padding-top:6px}
  .is-hit{background:var(--accent-bg);border-radius:var(--r-control);padding-left:8px;padding-right:8px}
</style>
