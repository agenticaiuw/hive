<script lang="ts">
  import { confirmRuleProposal, deleteRule, dismissRuleProposal, dryRunRuleProposal, fetchActiveRules, fetchProposedRules, fetchRuleTriage, resolveTriageCluster, updateRule } from '../../lib/api/client.js';
  import { addVaultEntry, deleteVaultEntry, fetchVaultEntries, type VaultEntry } from '../../lib/api/settings-api.js';
  import type { ActiveRuleItem, ProposedRule, TriageCluster } from '../../lib/types/hive.js';
  let { focus = '', showProposalsFirst = false }: { focus?: string; showProposalsFirst?: boolean } = $props();
  let rules = $state<ActiveRuleItem[]>([]), proposals = $state<ProposedRule[]>([]), clusters = $state<TriageCluster[]>([]), dryRuns = $state<Record<number, string>>({});
  let editingId = $state<number | null>(null), editText = $state(''), editScope = $state(''), saving = $state(false), editErr = $state(''), autoFocusedKey = $state('');
  let vault = $state<VaultEntry[]>([]), vaultQuery = $state(''), addingLogin = $state(false), site = $state(''), username = $state(''), password = $state('');
  const focusedRuleId = $derived.by(() => { const m = String(focus || '').trim().match(/^(?:ru?|rule):(\d+)$/i); return m ? Number(m[1]) : 0; });
  const filteredVault = $derived.by(() => { const q = vaultQuery.trim().toLowerCase(); return q ? vault.filter((v) => `${v.site} ${v.username || ''} ${v.label || ''}`.toLowerCase().includes(q)) : vault; });
  $effect(() => {
    void fetchActiveRules().then((r) => { rules = Array.isArray(r) ? r : []; }).catch(() => {});
    void fetchProposedRules().then((p) => { proposals = Array.isArray(p) ? p : []; }).catch(() => {});
    void fetchRuleTriage().then((t) => { clusters = Array.isArray(t?.clusters) ? t.clusters : []; }).catch(() => {});
    void fetchVaultEntries().then((v) => { vault = Array.isArray(v) ? v : []; }).catch(() => {});
  });
  const startEdit = (r: ActiveRuleItem): void => { editingId = r.id; editText = r.text; editScope = r.scope || ''; editErr = ''; };
  const cancelEdit = (): void => { editingId = null; editErr = ''; };
  const saveEdit = async (id: number): Promise<void> => {
    const text = editText.trim(), scope = editScope.trim(); if (!text || saving) return;
    saving = true; editErr = '';
    try { await updateRule(id, { text, scope }); rules = rules.map((r) => (r.id === id ? { ...r, text, scope } : r)); editingId = null; }
    catch (e) { editErr = e instanceof Error ? e.message : 'Could not save rule.'; } finally { saving = false; }
  };
  $effect(() => { if (!focusedRuleId || autoFocusedKey === focus) return; const hit = rules.find((r) => r.id === focusedRuleId); if (hit) { autoFocusedKey = focus; startEdit(hit); } });
  const dryRun = async (id: number): Promise<void> => { try { const r = await dryRunRuleProposal(id); dryRuns = { ...dryRuns, [id]: r.summary || (r.clean ? 'No conflicts found.' : `${r.false_positive_count ?? 0} matches`) }; } catch {} };
  const confirmProp = async (id: number): Promise<void> => { await confirmRuleProposal(id); proposals = proposals.filter((p) => p.id !== id); };
  const dismissProp = async (id: number): Promise<void> => { await dismissRuleProposal(id); proposals = proposals.filter((p) => p.id !== id); };
  const resolveCl = async (c: TriageCluster, action: 'merge' | 'narrow' | 'keep' | 'archive'): Promise<void> => { await resolveTriageCluster({ cluster_id: c.id, action, member_ids: c.items.map((i) => i.id), merged_text: c.merged_text, scope: c.proposed_scope, entity_kind: c.entity_kind }); clusters = clusters.filter((x) => x.id !== c.id); };
  const removeRule = async (id: number): Promise<void> => { await deleteRule(id); if (editingId === id) editingId = null; rules = rules.filter((r) => r.id !== id); };
  const saveLogin = async (): Promise<void> => { if (!site.trim() || !password) return; await addVaultEntry({ site: site.trim(), username: username.trim(), password }); site = ''; username = ''; password = ''; addingLogin = false; vault = await fetchVaultEntries().catch(() => vault); };
  const removeLogin = async (v: VaultEntry): Promise<void> => { await deleteVaultEntry(v); vault = vault.filter((x) => !(x.site === v.site && (x.username || '') === (v.username || '') && x.id === v.id)); };
</script>
{#if showProposalsFirst || proposals.length > 0 || clusters.length > 0}
  <section data-proposals-section="1"><h2 class="sec-h gap-h">Proposed Rules &amp; Triage</h2><div class="flat-list">
    {#each proposals as p (p.id)}<div class="flat-row stack" data-proposed-rule={p.id}><div class="bar-row"><span>{p.text}</span><span class="pill">{p.scope || 'Global'}</span></div>{#if dryRuns[p.id] || p.dry_run?.summary}<div class="muted">{dryRuns[p.id] ?? p.dry_run?.summary}</div>{/if}<div class="seg"><button type="button" class="btn primary" onclick={() => void confirmProp(p.id)}>Confirm rule</button><button type="button" class="btn" onclick={() => void dryRun(p.id)}>Dry run</button><button type="button" class="btn ghost" onclick={() => void dismissProp(p.id)}>Dismiss</button></div></div>{/each}
    {#each clusters as c (c.id)}<div class="flat-row stack" data-triage-cluster={c.id}><div class="bar-row"><span class="row-title">{c.title}</span><span class="pill">{c.reason}</span></div><div class="seg"><button type="button" class="btn primary" onclick={() => void resolveCl(c, c.recommended_action === 'narrow_scope' ? 'narrow' : 'merge')}>{c.recommended_action === 'narrow_scope' ? 'Narrow scope' : 'Merge duplicates'}</button><button type="button" class="btn" onclick={() => void resolveCl(c, 'keep')}>Keep all</button><button type="button" class="btn ghost" onclick={() => void resolveCl(c, 'archive')}>Archive</button></div></div>{/each}
  </div></section>
{/if}
<section data-rules-section="1"><h2 class="sec-h gap-h">Active Rules</h2><div class="flat-list">
  {#each rules as r (r.id)}
    {#if editingId === r.id}
      <div class={['flat-row', 'stack', focusedRuleId === r.id && 'is-hit']} data-active-rule={r.id} data-editing-rule={r.id}><span class="muted">Edit Rule R{r.id}</span><textarea rows={3} class="in-field" data-rule-edit-text={r.id} bind:value={editText} placeholder="Rule wording"></textarea><input type="text" class="in-field" data-rule-edit-scope={r.id} bind:value={editScope} placeholder="Scope (blank = global)" />{#if editErr}<div class="err-msg">{editErr}</div>{/if}<div class="seg"><button type="button" class="btn primary" data-rule-save={r.id} disabled={saving || !editText.trim()} onclick={() => void saveEdit(r.id)}>{saving ? 'Saving...' : 'Save'}</button><button type="button" class="btn" data-rule-cancel={r.id} disabled={saving} onclick={cancelEdit}>Cancel</button></div></div>
    {:else}
      <div class={['flat-row', focusedRuleId === r.id && 'is-hit']} data-active-rule={r.id}><span class="trunc">{r.text}</span><span class="row-end"><span class="pill">{r.scope || 'Global'}</span><button type="button" class="btn" data-rule-edit={r.id} onclick={() => startEdit(r)}>Edit</button><button type="button" class="btn ghost" onclick={() => void removeRule(r.id)}>Remove rule</button></span></div>
    {/if}
  {:else}<div class="muted pad">No active rules saved.</div>{/each}
</div></section>
<section data-vault-section="1">
  <div class="bar-row gap-h"><h2 class="sec-h">Saved Logins</h2><button type="button" class="btn" data-vault-add-toggle="1" onclick={() => { addingLogin = !addingLogin; }}>{addingLogin ? 'Cancel' : 'Add login'}</button></div>
  <div class="flat-list">
    {#if addingLogin}<div class="flat-row stack" data-vault-form="1"><div class="seg"><input type="text" class="in-field" placeholder="Website (e.g. example.com)" data-vault-site="1" bind:value={site} /><input type="text" class="in-field" placeholder="Username or email" data-vault-user="1" bind:value={username} /></div><div class="seg"><input type="password" class="in-field" placeholder="Password" data-vault-pass="1" bind:value={password} /><button type="button" class="btn primary" data-vault-save="1" disabled={!site.trim() || !password} onclick={() => void saveLogin()}>Save login</button></div></div>{/if}
    {#if vault.length > 0}<div class="flat-row"><input type="search" class="in-field" placeholder="Filter saved logins..." aria-label="Filter saved logins" bind:value={vaultQuery} /></div>{/if}
    {#each filteredVault as v, i (`${v.id ?? ''}:${v.site}:${v.username ?? ''}:${i}`)}<div class="flat-row" data-vault-row={v.site}><span class="row-title">{v.site || v.label}</span><span class="row-end"><span class="muted">{v.username || v.last4 || ''}</span><button type="button" class="btn ghost" data-vault-delete={v.site} onclick={() => void removeLogin(v)}>Remove login</button></span></div>{:else}<div class="muted pad">No saved logins yet.</div>{/each}
  </div>
</section>
<style>
  .stack{flex-direction:column;align-items:stretch;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .gap-h{margin-bottom:8px} .err-msg{font-size:var(--t-meta);color:var(--alert)} .pad{padding:8px 4px}
</style>
