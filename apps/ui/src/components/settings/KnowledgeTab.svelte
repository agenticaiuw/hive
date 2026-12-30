<script lang="ts">
  import { deleteMemory, deleteObject, fetchMemoryById, fetchObjectById, loadAllMemories, loadAllObjects, scrollSettingsFocus, updateMemory, updateObject, type DataObjectItem, type MemoryItem } from '../../lib/api/settings-api.js';
  const OBJ_STATUSES = ['open', 'active', 'resolved', 'archived'] as const;
  let { focus = '' }: { focus?: string } = $props();
  let subView = $state<'facts' | 'objects'>('facts'), kbFrame = $state(false), kbQuery = $state(''), loaded = $state(false);
  let memories = $state<MemoryItem[]>([]), objects = $state<DataObjectItem[]>([]), autoFocusKey = $state(''), busy = $state(false), err = $state('');
  let editMemId = $state<string | null>(null), memKey = $state(''), memTitle = $state(''), memVal = $state(''), memCat = $state('');
  let editObjId = $state<string | null>(null), objTitle = $state(''), objScope = $state(''), objStatus = $state('open'), objData = $state('{}'), bcInv = $state(''), bcDet = $state(''), bcPrev = $state('');
  const focusedMemId = $derived(String(focus || '').trim().match(/^(?:m|memory):(.+)$/i)?.[1]?.trim() ?? '');
  const focusedObjId = $derived(String(focus || '').trim().match(/^(?:o|object):(.+)$/i)?.[1]?.trim() ?? '');
  const loadKb = async (q: string): Promise<void> => { const [m, o] = await Promise.all([loadAllMemories(q).catch(() => []), loadAllObjects(q).catch(() => [])]); memories = m; objects = o; loaded = true; };
  $effect(() => { void loadKb(''); });
  async function runMut(fn: () => Promise<void>, fallback: string): Promise<void> { if (busy) return; busy = true; err = ''; try { await fn(); } catch (e) { err = e instanceof Error ? e.message : fallback; } finally { busy = false; } }
  function startEditMem(m: MemoryItem): void { editMemId = String(m.id); editObjId = null; memKey = m.key || m.name || m.host || m.title || ''; memTitle = m.title && m.title !== memKey ? m.title : (m.relation || ''); memVal = m.value || m.notes || m.steps || ''; memCat = m.category || ''; err = ''; }
  function startEditObj(o: DataObjectItem): void { editObjId = String(o.id); editMemId = null; objTitle = o.title || ''; objScope = o.scope || ''; objStatus = o.status || 'open'; err = ''; const d = o.data && typeof o.data === 'object' ? o.data : {}; bcInv = typeof d.invariant === 'string' ? d.invariant : ''; bcDet = typeof d.detection_pattern === 'string' ? d.detection_pattern : ''; bcPrev = typeof d.prevention_guard === 'string' ? d.prevention_guard : ''; objData = JSON.stringify(d, null, 2); }
  const saveMem = (m: MemoryItem): Promise<void> => runMut(async () => {
    const key = memKey.trim(), value = memVal.trim(), category = memCat.trim(), title = memTitle.trim(); if (!key && !title && !value) return;
    await updateMemory(Number(m.id), { key: key || title, value, category, ...(title ? { title } : {}) });
    memories = memories.map((x) => (String(x.id) === String(m.id) ? { ...x, key: key || title, title: title || x.title, value, category } : x)); editMemId = null;
  }, 'Could not save memory.');
  const removeMem = (m: MemoryItem): Promise<void> => runMut(async () => { await deleteMemory(Number(m.id)); memories = memories.filter((x) => String(x.id) !== String(m.id)); if (editMemId === String(m.id)) editMemId = null; }, 'Could not archive memory.');
  const saveObj = (o: DataObjectItem): Promise<void> => runMut(async () => {
    let parsed: Record<string, unknown> = {};
    try { const raw = objData.trim() ? JSON.parse(objData) : {}; if (!raw || typeof raw !== 'object' || Array.isArray(raw)) throw new Error('Data must be a JSON object.'); parsed = raw as Record<string, unknown>; }
    catch (e) { throw new Error(e instanceof Error && e.message.includes('object') ? e.message : 'Invalid JSON in object data.'); }
    if (o.kind === 'bug_class') { for (const [k, v] of [['invariant', bcInv], ['detection_pattern', bcDet], ['prevention_guard', bcPrev]] as const) if (v.trim() || k in parsed) parsed = { ...parsed, [k]: v.trim() }; }
    const patch = { kind: o.kind, title: objTitle.trim(), scope: objScope.trim(), status: objStatus.trim() || 'open', data: parsed }, upd = await updateObject(Number(o.id), patch);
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
      const hit = objects.find((o) => String(o.id) === focusedObjId);
      if (hit) { startEditObj(hit); scrollSettingsFocus('data-object-id', focusedObjId); }
      else if (/^\d+$/.test(focusedObjId)) void fetchObjectById(Number(focusedObjId)).then((f) => { if (!f) return; if (!objects.some((o) => String(o.id) === String(f.id))) objects = [f, ...objects]; startEditObj(f); scrollSettingsFocus('data-object-id', String(f.id)); });
    }
  });
  const statusesFor = (c: string): string[] => (c && !(OBJ_STATUSES as readonly string[]).includes(c) ? [c, ...OBJ_STATUSES] : [...OBJ_STATUSES]);
  const memRows = $derived(memories.slice(0, 60).map((m, i) => ({ m, i, mid: String(m.id) })));
  const objRows = $derived(objects.slice(0, 60).map((o, i) => ({ o, i, oid: String(o.id) })));
</script>
<section class="flat-list" data-settings-section="knowledge">
  <div class="flat-row kb-bar">
    <div class="seg" role="tablist" aria-label="Knowledge views"><button type="button" role="tab" class={['btn', !kbFrame && subView === 'facts' && 'active-ctl']} aria-selected={!kbFrame && subView === 'facts'} data-knowledge-view="facts" onclick={() => { kbFrame = false; subView = 'facts'; }}>Facts</button><button type="button" role="tab" class={['btn', !kbFrame && subView === 'objects' && 'active-ctl']} aria-selected={!kbFrame && subView === 'objects'} data-knowledge-view="objects" onclick={() => { kbFrame = false; subView = 'objects'; }}>Objects</button></div>
    <input type="search" class="in-field kb-search" placeholder="Search facts and objects..." aria-label="Search knowledge" data-knowledge-search="1" bind:value={kbQuery} oninput={() => void loadKb(kbQuery)} />
    <button type="button" class={['btn', kbFrame && 'active-ctl']} data-knowledge-iframe-toggle="1" onclick={() => { kbFrame = !kbFrame; }}>{kbFrame ? 'Inline list' : 'Full view'}</button>
  </div>
  {#if kbFrame}<iframe class="kb-frame" src="/api/knowledge/view?tab=facts&chrome=single" title="Knowledge explorer" data-knowledge-iframe="1"></iframe>
  {:else if subView === 'facts'}
    {#each memRows as { m, i, mid } (m.id ?? i)}
      {#if editMemId === mid}
        <div class={['flat-row', 'stack', focusedMemId === mid && 'is-hit']} data-memory-id={mid} data-editing-memory={mid} data-knowledge-item={i}>
          <div class="bar-row"><span class="muted">Edit memory</span><span class="pill">{m.tier || 'profile'}</span></div>
          <div class="kb-grid"><input type="text" class="in-field" data-memory-edit-key={mid} bind:value={memKey} placeholder="Key or title" /><input type="text" class="in-field" data-memory-edit-category={mid} bind:value={memCat} placeholder="Category" /></div>
          {#if m.tier === 'contact' || m.tier === 'playbook' || memTitle}<input type="text" class="in-field" data-memory-edit-title={mid} bind:value={memTitle} placeholder={m.tier === 'contact' ? 'Relation' : 'Title'} />{/if}
          <textarea rows={3} class="in-field" data-memory-edit-value={mid} bind:value={memVal} placeholder="Value or details"></textarea>
          {#if err}<div class="err-msg">{err}</div>{/if}
          <div class="bar-row"><div class="seg"><button type="button" class="btn primary" data-memory-save={mid} disabled={busy} onclick={() => void saveMem(m)}>{busy ? 'Saving...' : 'Save'}</button><button type="button" class="btn" data-memory-cancel={mid} disabled={busy} onclick={() => { editMemId = null; err = ''; }}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-memory-delete={mid} disabled={busy} onclick={() => void removeMem(m)}>Archive</button></div>
        </div>
      {:else}<div class={['flat-row', focusedMemId === mid && 'is-hit']} data-memory-id={mid} data-knowledge-item={i}><button type="button" class="kb-row-btn" data-memory-open={mid} onclick={() => startEditMem(m)}><span class="trunc row-title">{m.title || m.key || m.value || 'Fact'}</span><span class="row-end">{#if m.value && (m.title || m.key)}<span class="muted trunc val">{m.value}</span>{/if}<span class="pill">{m.category || m.tier || 'fact'}</span></span></button></div>{/if}
    {:else}<div class="muted pad">No matching knowledge items.</div>{/each}
  {:else}
    {#each objRows as { o, i, oid } (o.id ?? i)}
      {#if editObjId === oid}
        <div class={['flat-row', 'stack', focusedObjId === oid && 'is-hit']} data-object-id={oid} data-editing-object={oid} data-knowledge-item={i}>
          <div class="bar-row"><span class="muted">Inspect object</span><span class="pill accent">{o.kind || 'object'}</span></div>
          <div class="kb-grid"><input type="text" class="in-field" data-object-edit-title={oid} bind:value={objTitle} placeholder="Title" /><input type="text" class="in-field" data-object-edit-scope={oid} bind:value={objScope} placeholder="Scope (e.g. project:hive)" /></div>
          <div class="seg" role="group" aria-label="Object status">{#each statusesFor(objStatus) as st (st)}<button type="button" class={['btn', objStatus === st && 'active-ctl']} data-object-status-opt={st} onclick={() => { objStatus = st; }}>{st}</button>{/each}</div>
          {#if o.kind === 'bug_class'}<input type="text" class="in-field" data-object-edit-invariant={oid} bind:value={bcInv} placeholder="Invariant" /><input type="text" class="in-field" data-object-edit-detection={oid} bind:value={bcDet} placeholder="Detection pattern" /><input type="text" class="in-field" data-object-edit-prevention={oid} bind:value={bcPrev} placeholder="Prevention guard" />{/if}
          <textarea rows={5} class="in-field mono-in" data-object-edit-data={oid} bind:value={objData} placeholder="Structured JSON data"></textarea>
          {#if err}<div class="err-msg">{err}</div>{/if}
          <div class="bar-row"><div class="seg"><button type="button" class="btn primary" data-object-save={oid} disabled={busy} onclick={() => void saveObj(o)}>{busy ? 'Saving...' : 'Save'}</button><button type="button" class="btn" data-object-cancel={oid} disabled={busy} onclick={() => { editObjId = null; err = ''; }}>Cancel</button></div><button type="button" class="btn ghost del-btn" data-object-delete={oid} disabled={busy} onclick={() => void removeObj(o)}>Delete</button></div>
        </div>
      {:else}<div class={['flat-row', focusedObjId === oid && 'is-hit']} data-object-id={oid} data-knowledge-item={i}><button type="button" class="kb-row-btn" data-object-open={oid} onclick={() => startEditObj(o)}><span class="trunc row-title">{o.title || o.kind || 'Object'}</span><span class="row-end">{#if o.scope}<span class="muted trunc val">{o.scope}</span>{/if}<span class="pill">{o.kind || 'object'}</span></span></button></div>{/if}
    {:else}<div class="muted pad">No matching objects.</div>{/each}
  {/if}
</section>
<style>
  .seg{display:flex;align-items:center;gap:6px;flex-wrap:wrap} .stack{flex-direction:column;align-items:stretch;gap:8px} .bar-row{display:flex;justify-content:space-between;align-items:center;gap:8px}
  .kb-bar{flex-wrap:wrap;gap:8px} .kb-search{flex:1;min-width:160px} .kb-grid{display:grid;grid-template-columns:1fr 1fr;gap:8px} .kb-row-btn{width:100%;display:flex;align-items:center;justify-content:space-between;gap:10px;text-align:left}
  .active-ctl{background:var(--accent-bg);border-color:var(--accent);color:var(--link)} .kb-frame{width:100%;height:500px;border:0;display:block;background:var(--bg)}
  .mono-in{font-family:var(--mono);font-size:12px} .val{max-width:240px} .pad{padding:8px 4px} .err-msg,.del-btn:hover{color:var(--alert)} .err-msg{font-size:var(--t-meta)}
  .is-hit{background:var(--accent-bg);border-radius:var(--r-control);padding-left:8px;padding-right:8px;outline:1px solid var(--accent)}
</style>
