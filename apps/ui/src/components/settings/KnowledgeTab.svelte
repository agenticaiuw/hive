<script lang="ts">
  import { deleteMemory, deleteObject, fetchMemoryById, fetchObjectById, formatScopeLabel, loadAllMemories, loadAllObjects, scrollSettingsFocus, updateMemory, updateObject, type DataObjectItem, type MemoryItem } from '../../lib/api/settings-api.js';
  const OBJ_STATUSES = ['open', 'active', 'resolved', 'archived'] as const;
  const INTERNAL_KINDS = new Set(['bug_class', 'hive_config', 'hive_event', 'transcript', 'clarification_trajectory', 'provider_health', 'manager_decision', 'manager_status']);
  const NOTE_KEYS = ['notes', 'summary', 'description'] as const;
  const isInternal = (o: DataObjectItem): boolean => INTERNAL_KINDS.has(String(o.kind || '').trim().toLowerCase());
  const humanize = (s: string): string => { const c = String(s || '').replace(/_/g, ' ').trim(); return c ? c.charAt(0).toUpperCase() + c.slice(1) : ''; };
  const isEpochVal = (k: string, v: unknown): boolean => typeof v === 'number' && ((v > 1e11 && v < 1e14) || /(?:_at|_ms|timestamp)$/i.test(k));
  const summaryRowsFor = (o: DataObjectItem, skipKey: string): Array<[string, string]> => Object.entries(o.data && typeof o.data === 'object' ? o.data : {}).flatMap(([k, v]): Array<[string, string]> => {
    if (k.startsWith('_') || k === skipKey || v == null || v === '' || isEpochVal(k, v)) return [];
    if (typeof v === 'boolean') return [[humanize(k), v ? 'Yes' : 'No']];
    if (typeof v === 'string' || typeof v === 'number') return [[humanize(k), String(v)]];
    return Array.isArray(v) && v.length > 0 && v.length <= 6 && v.every((x) => typeof x === 'string' || typeof x === 'number') ? [[humanize(k), v.join(', ')]] : [];
  }).slice(0, 8);
  let { focus = '', devMode = false }: { focus?: string; devMode?: boolean } = $props();
  let subView = $state<'facts' | 'objects'>('facts'), kbFrame = $state(false), kbQuery = $state(''), showInternal = $state(false), loaded = $state(false);
  let memories = $state<MemoryItem[]>([]), objects = $state<DataObjectItem[]>([]), autoFocusKey = $state(''), busy = $state(false), err = $state('');
  let editMemId = $state<string | null>(null), memKey = $state(''), memTitle = $state(''), memVal = $state(''), memCat = $state('');
  let editObjId = $state<string | null>(null), objTitle = $state(''), objScope = $state(''), objStatus = $state('open'), bcInv = $state(''), bcDet = $state(''), bcPrev = $state(''), objNotes = $state(''), objNotesKey = $state('notes');
  const focusedMemId = $derived(String(focus || '').trim().match(/^(?:m|memory):(.+)$/i)?.[1]?.trim() ?? '');
  const focusedObjId = $derived(String(focus || '').trim().match(/^(?:o|object):(.+)$/i)?.[1]?.trim() ?? '');
  const loadKb = async (q: string): Promise<void> => { const [m, o] = await Promise.all([loadAllMemories(q).catch(() => []), loadAllObjects(q).catch(() => [])]); memories = m; objects = o; loaded = true; };
  $effect(() => { void loadKb(''); });
  async function runMut(fn: () => Promise<void>, fallback: string): Promise<void> { if (busy) return; busy = true; err = ''; try { await fn(); } catch (e) { err = e instanceof Error ? e.message : fallback; } finally { busy = false; } }
  function startEditMem(m: MemoryItem): void { editMemId = String(m.id); editObjId = null; memKey = m.key || m.name || m.host || m.title || ''; memTitle = m.title && m.title !== memKey ? m.title : (m.relation || ''); memVal = m.value || m.notes || m.steps || ''; memCat = m.category || ''; err = ''; }
  function startEditObj(o: DataObjectItem): void {
    editObjId = String(o.id); editMemId = null; objTitle = o.title || ''; objScope = o.scope || ''; objStatus = o.status || 'open'; err = '';
    const d = o.data && typeof o.data === 'object' ? o.data : {}, nk = NOTE_KEYS.find((k) => typeof d[k] === 'string') ?? 'notes';
    bcInv = typeof d.invariant === 'string' ? d.invariant : ''; bcDet = typeof d.detection_pattern === 'string' ? d.detection_pattern : ''; bcPrev = typeof d.prevention_guard === 'string' ? d.prevention_guard : '';
    objNotesKey = nk; objNotes = typeof d[nk] === 'string' ? String(d[nk]) : (o.summary || '');
  }
  const saveMem = (m: MemoryItem): Promise<void> => runMut(async () => {
    const key = memKey.trim(), value = memVal.trim(), category = memCat.trim(), title = memTitle.trim(); if (!key && !title && !value) return;
    await updateMemory(Number(m.id), { key: key || title, value, category, ...(title ? { title } : {}) });
    memories = memories.map((x) => (String(x.id) === String(m.id) ? { ...x, key: key || title, title: title || x.title, value, category } : x)); editMemId = null;
  }, 'Could not save memory.');
  const removeMem = (m: MemoryItem): Promise<void> => runMut(async () => { await deleteMemory(Number(m.id)); memories = memories.filter((x) => String(x.id) !== String(m.id)); if (editMemId === String(m.id)) editMemId = null; }, 'Could not archive memory.');
  const saveObj = (o: DataObjectItem): Promise<void> => runMut(async () => {
    const nextData: Record<string, unknown> = o.data && typeof o.data === 'object' && !Array.isArray(o.data) ? { ...o.data } : {};
    if (o.kind === 'bug_class') { for (const [k, v] of [['invariant', bcInv], ['detection_pattern', bcDet], ['prevention_guard', bcPrev]] as const) if (v.trim() || k in nextData) nextData[k] = v.trim(); }
    else if (objNotes.trim() || objNotesKey in nextData) nextData[objNotesKey] = objNotes.trim();
    const patch = { kind: o.kind, title: objTitle.trim(), scope: objScope.trim(), status: objStatus.trim() || 'open', data: nextData }, upd = await updateObject(Number(o.id), patch);
    objects = objects.map((x) => (String(x.id) === String(o.id) ? (upd ?? { ...x, ...patch }) : x)); editObjId = null;
  }, 'Could not save object.');
  const removeObj = (o: DataObjectItem): Promise<void> => runMut(async () => { await deleteObject(Number(o.id)); objects = objects.filter((x) => String(x.id) !== String(o.id)); if (editObjId === String(o.id)) editObjId = null; }, 'Could not delete object.');
  $effect(() => {
    if (!focus || autoFocusKey === focus) return;
    if (focusedMemId) {
      subView = 'facts'; kbFrame = false; if (!loaded) return; autoFocusKey = focus;
      const hit = memories.find((m) => String(m.id) === focusedMemId);
      if (hit) { startEditMem(hit); scrollSettingsFocus('data-memory-id', focusedMemId); }
      else if (/^\d+$/.test(focusedMemId)) void fetchMemoryById(Number(focusedMemId)).then((f) => { if (!f) return; if (!memories.some((m) => String(m.id) === String(f.id))) memories = [f, ...memories]; startEditMem(f); scrollSettingsFocus('data-memory-id', String(f.id)); });
    } else if (focusedObjId) {
      subView = 'objects'; kbFrame = false; if (!loaded) return; autoFocusKey = focus;
      const openHit = (item: DataObjectItem): void => { if (devMode && isInternal(item)) showInternal = true; startEditObj(item); scrollSettingsFocus('data-object-id', String(item.id)); };
      const hit = objects.find((o) => String(o.id) === focusedObjId);
      if (hit) openHit(hit);
      else if (/^\d+$/.test(focusedObjId)) void fetchObjectById(Number(focusedObjId)).then((f) => { if (!f) return; if (!objects.some((o) => String(o.id) === String(f.id))) objects = [f, ...objects]; openHit(f); });
    }
  });
  const statusesFor = (c: string): string[] => (c && !(OBJ_STATUSES as readonly string[]).includes(c) ? [c, ...OBJ_STATUSES] : [...OBJ_STATUSES]);
  const visibleObjects = $derived(objects.filter((o) => String(o.id) === focusedObjId || String(o.id) === editObjId || !isInternal(o) || (devMode && showInternal)));
  const memRows = $derived(memories.slice(0, 60).map((m, i) => ({ m, i, mid: String(m.id) })));
  const objRows = $derived(visibleObjects.slice(0, 60).map((o, i) => ({ o, i, oid: String(o.id) })));
</script>
<section class="flat-list" data-settings-section="knowledge">
  <div class="flat-row kb-bar">
    <div class="seg" role="tablist" aria-label="Knowledge views"><button type="button" role="tab" class={['btn', !kbFrame && subView === 'facts' && 'active-ctl']} aria-selected={!kbFrame && subView === 'facts'} data-knowledge-view="facts" onclick={() => { kbFrame = false; subView = 'facts'; }}>Facts</button><button type="button" role="tab" class={['btn', !kbFrame && subView === 'objects' && 'active-ctl']} aria-selected={!kbFrame && subView === 'objects'} data-knowledge-view="objects" onclick={() => { kbFrame = false; subView = 'objects'; }}>Objects</button></div>
    <input type="search" class="in-field kb-search" placeholder="Search facts and objects..." aria-label="Search knowledge" data-knowledge-search="1" bind:value={kbQuery} oninput={() => void loadKb(kbQuery)} />
    {#if devMode && subView === 'objects' && !kbFrame}<button type="button" role="switch" aria-checked={showInternal} class={['btn', showInternal && 'active-ctl']} data-knowledge-internal-toggle="1" onclick={() => { showInternal = !showInternal; }}>Internal Guards</button>{/if}
    <button type="button" class={['btn', kbFrame && 'active-ctl']} data-knowledge-iframe-toggle="1" onclick={() => { kbFrame = !kbFrame; }}>{kbFrame ? 'Inline list' : 'Full view'}</button>
  </div>
  {#if kbFrame}<iframe class="kb-frame" src="/api/knowledge/view?tab=facts&chrome=single" title="Knowledge explorer" data-knowledge-iframe="1"></iframe>
  {:else if subView === 'facts'}
    {#each memRows as { m, i, mid } (m.id ?? i)}
      {#if editMemId === mid}
        <div class={['flat-row', 'stack', focusedMemId === mid && 'is-hit']} data-memory-id={mid} data-editing-memory={mid} data-knowledge-item={i}>
          <div class="bar-row"><span class="muted">Edit memory</span><span class="pill">{humanize(m.tier || 'profile')}</span></div>
          <div class="kb-grid"><div class="field-col"><label class="field-lbl" for={`mem-key-${mid}`}>Name</label><input id={`mem-key-${mid}`} type="text" class="in-field" data-memory-edit-key={mid} bind:value={memKey} placeholder="Name or key" /></div><div class="field-col"><label class="field-lbl" for={`mem-cat-${mid}`}>Category</label><input id={`mem-cat-${mid}`} type="text" class="in-field" data-memory-edit-category={mid} bind:value={memCat} placeholder="Category" /></div></div>
          {#if m.tier === 'contact' || m.tier === 'playbook' || memTitle}<div class="field-col"><label class="field-lbl" for={`mem-title-${mid}`}>Title / Relation</label><input id={`mem-title-${mid}`} type="text" class="in-field" data-memory-edit-title={mid} bind:value={memTitle} placeholder={m.tier === 'contact' ? 'Relation' : 'Title'} /></div>{/if}
          <div class="field-col"><label class="field-lbl" for={`mem-val-${mid}`}>Details</label><textarea id={`mem-val-${mid}`} rows={3} class="in-field" data-memory-edit-value={mid} bind:value={memVal} placeholder="Value or details"></textarea></div>
          {#if err}<div class="err-msg">{err}</div>{/if}
          <div class="bar-row"><div class="seg"><button type="button" class="btn primary" data-memory-save={mid} disabled={busy} onclick={() => void saveMem(m)}>{busy ? 'Saving...' : 'Save'}</button><button type="button" class="btn" data-memory-cancel={mid} disabled={busy} onclick={() => { editMemId = null; err = ''; }}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-memory-delete={mid} disabled={busy} onclick={() => void removeMem(m)}>Archive</button></div>
        </div>
      {:else}<div class={['flat-row', focusedMemId === mid && 'is-hit']} data-memory-id={mid} data-knowledge-item={i}><button type="button" class="kb-row-btn" data-memory-open={mid} onclick={() => startEditMem(m)}><span class="trunc row-title">{m.title || m.key || m.value || 'Fact'}</span><span class="row-end">{#if m.value && (m.title || m.key)}<span class="muted trunc val">{m.value}</span>{/if}<span class="pill">{humanize(m.category || m.tier || 'fact')}</span></span></button></div>{/if}
    {:else}<div class="muted pad">No matching knowledge items.</div>{/each}
  {:else}
    {#each objRows as { o, i, oid } (o.id ?? i)}
      {#if editObjId === oid}
        <div class={['flat-row', 'stack', focusedObjId === oid && 'is-hit']} data-object-id={oid} data-editing-object={oid} data-knowledge-item={i}>
          <div class="bar-row"><span class="muted">{o.kind === 'bug_class' ? 'Internal guard' : 'Edit object'}</span><span class="pill accent">{humanize(o.kind || 'object')}</span></div>
          <div class="kb-grid"><div class="field-col"><label class="field-lbl" for={`obj-title-${oid}`}>Title</label><input id={`obj-title-${oid}`} type="text" class="in-field" data-object-edit-title={oid} bind:value={objTitle} placeholder="Title" /></div><div class="field-col"><label class="field-lbl" for={`obj-scope-${oid}`}>Applies to</label><input id={`obj-scope-${oid}`} type="text" class="in-field" data-object-edit-scope={oid} bind:value={objScope} placeholder="Blank for Global" /></div></div>
          <div class="field-col"><span class="field-lbl">Status</span><div class="seg" role="group" aria-label="Status">{#each statusesFor(objStatus) as st (st)}<button type="button" class={['btn', objStatus === st && 'active-ctl']} data-object-status-opt={st} onclick={() => { objStatus = st; }}>{humanize(st)}</button>{/each}</div></div>
          {#if o.kind === 'bug_class'}
            <div class="field-col"><label class="field-lbl" for={`obj-inv-${oid}`}>What should always hold</label><input id={`obj-inv-${oid}`} type="text" class="in-field" data-object-edit-invariant={oid} bind:value={bcInv} placeholder="Expected invariant" /></div>
            <div class="field-col"><label class="field-lbl" for={`obj-det-${oid}`}>Detection pattern</label><input id={`obj-det-${oid}`} type="text" class="in-field" data-object-edit-detection={oid} bind:value={bcDet} placeholder="Pattern to detect" /></div>
            <div class="field-col"><label class="field-lbl" for={`obj-prev-${oid}`}>Guard / test</label><input id={`obj-prev-${oid}`} type="text" class="in-field" data-object-edit-prevention={oid} bind:value={bcPrev} placeholder="Verification guard or test" /></div>
          {:else}
            {#each summaryRowsFor(o, objNotesKey) as [k, v] (k)}<div class="kv-row"><span class="faint">{k}</span><span class="muted trunc">{v}</span></div>{/each}
            <div class="field-col"><label class="field-lbl" for={`obj-notes-${oid}`}>Notes</label><textarea id={`obj-notes-${oid}`} rows={3} class="in-field" data-object-edit-notes={oid} bind:value={objNotes} placeholder="Notes or summary"></textarea></div>
          {/if}
          {#if err}<div class="err-msg">{err}</div>{/if}
          <div class="bar-row"><div class="seg"><button type="button" class="btn primary" data-object-save={oid} disabled={busy} onclick={() => void saveObj(o)}>{busy ? 'Saving...' : 'Save'}</button><button type="button" class="btn" data-object-cancel={oid} disabled={busy} onclick={() => { editObjId = null; err = ''; }}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-object-delete={oid} disabled={busy} onclick={() => void removeObj(o)}>Delete</button></div>
        </div>
      {:else}<div class={['flat-row', focusedObjId === oid && 'is-hit']} data-object-id={oid} data-knowledge-item={i}><button type="button" class="kb-row-btn" data-object-open={oid} onclick={() => startEditObj(o)}><span class="trunc row-title">{o.title || humanize(o.kind || 'object')}</span><span class="row-end">{#if o.scope}<span class="muted trunc val">{formatScopeLabel(o.scope).label}</span>{/if}<span class="pill">{humanize(o.kind || 'object')}</span></span></button></div>{/if}
    {:else}<div class="muted pad">No matching objects.</div>{/each}
  {/if}
</section>
<style>
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:10px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .kb-bar{flex-wrap:wrap;gap:8px} .kb-search{flex:1;min-width:160px} .kb-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px} .kb-row-btn{width:100%;display:flex;align-items:center;justify-content:space-between;gap:10px;text-align:left}
  .field-col{display:flex;flex-direction:column;gap:4px} .field-lbl{font-size:var(--t-meta);color:var(--muted)} .kv-row{display:flex;justify-content:space-between;align-items:center;gap:12px;font-size:var(--t-meta);padding:2px 0}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .kb-frame{width:100%;height:500px;border:0;display:block;background:var(--bg)}
  .val{max-width:240px} .pad{padding:8px 4px} .err-msg,.del-btn:hover{color:var(--alert)} .err-msg{font-size:var(--t-meta)}
  .is-hit{background:var(--accent-bg);border-radius:var(--r-control);padding-left:8px;padding-right:8px;outline:1px solid var(--accent)}
</style>
