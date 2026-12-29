// Shared web/mobile/extension attachment composer. Keep drafts until sending succeeds.
const _tc = import.meta.url.startsWith('data:') ? null : await import('./trace-craft.js').catch(() => null);
export const summarizeStepGroup = (...a) => (_tc ? _tc.summarizeStepGroup(...a) : `${(a[0] || []).length} steps`);
export const renderAnsiAndFileLinksHtml = (...a) => (_tc ? _tc.renderAnsiAndFileLinksHtml(...a) : (a[1] ? a[1](a[0]) : String(a[0] ?? '')));
export const MAX_ATTACHMENT = 25 * 1024 * 1024;
const isEndTurnObj = v => Boolean(v && typeof v === 'object' && !Array.isArray(v) && (typeof v.done === 'boolean' || v.tool === 'end_turn' || v.name === 'end_turn'));
export function stripTrailingEndTurn(raw) {
  let s = String(raw || '').trim();
  for (;;) {
    const fenced = s.match(/```(?:json)?\s*(\{[\s\S]*?\})\s*```$/i);
    if (fenced) { try { if (isEndTurnObj(JSON.parse(fenced[1]))) { s = s.slice(0, fenced.index).trim(); continue; } } catch {} }
    if (!s.endsWith('}')) return s;
    let stripped = false;
    for (let i = s.lastIndexOf('{'); i >= 0; i = i ? s.lastIndexOf('{', i - 1) : -1) {
      const tail = s.slice(i);
      if (!tail.includes('"done"') && !tail.includes('"end_turn"')) continue;
      try { if (isEndTurnObj(JSON.parse(tail))) { s = s.slice(0, i).trim(); stripped = true; break; } } catch {}
    }
    if (!stripped) return s;
  }
}
function markStaleRunning(task, logs) {
  const working = task?.status === 'working';
  let lastTurn = -1;
  for (let i = logs.length - 1; i >= 0; i--) { const w = String(logs[i]?.who || ''); if (w.startsWith('owner') || w === 'agent' || w === 'done') { lastTurn = i; break; } }
  const stale = (r, i) => r?.who === 'tool-item' && String(r.text || '').includes('inProgress') && (!working || i < lastTurn);
  return logs.some(stale) ? logs.map((r, i) => stale(r, i) ? { ...r, _staleRunning: true } : r) : logs;
}
// Route the selected Hive task's replies without changing the source transcript
// or its pagination cursors. External sessions keep their original transcript.
export function sessionContent(task, rows) {
  const replies = [], logs = [];
  const managed = task?.id > 0 && task.agent_role !== 'external' && task.mode !== 'external';
  if (!managed) return { replies, logs: markStaleRunning(task, rows) };
  const seen = new Set();
  for (const row of rows) {
    if (row.task_id && row.task_id !== task.id) { logs.push(row); continue; }
    if (row.who === 'agent') {
      const text = stripTrailingEndTurn(row.text).replace(/<!--[\s\S]*?-->/g, '').trim();
      if (text && text !== replies.at(-1)?.text) replies.push({ ...row, text });
      if (text) { seen.add(text); logs.push({ ...row, text }); }
    } else if (row.who === 'model input') {
      continue;
    } else if (row.who !== 'done' || !seen.has(String(row.text || '').trim())) {
      logs.push(row);
    }
  }
  if (task.status === 'needs' && !isNeedsError(task)) {
    const question = logs.findLastIndex(r => r.who === 'needs you' && (!r.task_id || r.task_id === task.id));
    if (question >= 0) logs.splice(question, 1);
  }
  return { replies: replies.reverse(), logs: markStaleRunning(task, logs) };
}

export function splitWorkspaceReplies(rows, replies, checkedLogId = 0, pinnedIds = null) {
  if (!replies?.length) return { visible: [], earlier: [] };
  let lastOwnerId = 0;
  for (let i = (rows?.length || 0) - 1; i >= 0; i--) if (String(rows[i]?.who || '').startsWith('owner')) { lastOwnerId = Number(rows[i].id) || 0; break; }
  const visIds = new Set(pinnedIds ? [...pinnedIds].map(Number).filter(n => n > 0) : []);
  for (const r of replies) { const id = Number(r.id) || 0; if ((checkedLogId > 0 && id > checkedLogId) || (lastOwnerId > 0 && id > lastOwnerId)) visIds.add(id); }
  if (!visIds.size) visIds.add(Number(replies[0].id));
  return { visible: replies.filter(r => visIds.has(Number(r.id))).sort((a, b) => (Number(a.id) || 0) - (Number(b.id) || 0)), earlier: replies.filter(r => !visIds.has(Number(r.id))) };
}
export const isPanelTaskUnread = t => !!t && (t.status === 'done' || t.status === 'needs') && !(Number(t.reviewed_at) > 0 && Number(t.reviewed_at) >= Number(t.updated));
export const sortPanelTasks = tasks => [...(tasks || [])].sort((a, b) => (Number(b.updated) || 0) - (Number(a.updated) || 0) || (Number(b.id) || 0) - (Number(a.id) || 0));
export const isReviewed = t => !t || t.status !== 'done' || (t.reviewed_at > 0 && t.reviewed_at >= t.updated);
export function sendsOnEnter(e) { return e.key === 'Enter' && !e.shiftKey && !e.isComposing; }
export function voiceWav(blocks, rate) {
  if (!blocks.length) throw new Error('No audio captured. Try recording again.');
  const size = blocks[0].length, step = rate / 16000, count = Math.floor(blocks.length * size / step);
  const wav = new Uint8Array(44 + count * 2), header = new DataView(wav.buffer);
  const tag = (offset, text) => wav.set(new TextEncoder().encode(text), offset);
  tag(0, 'RIFF'); header.setUint32(4, wav.length - 8, true); tag(8, 'WAVEfmt ');
  header.setUint32(16, 16, true); header.setUint16(20, 1, true); header.setUint16(22, 1, true);
  header.setUint32(24, 16000, true); header.setUint32(28, 32000, true);
  header.setUint16(32, 2, true); header.setUint16(34, 16, true); tag(36, 'data'); header.setUint32(40, count * 2, true);
  for (let i = 0, j = 0; i < count; i++) {
    const start = j, end = Math.round((i + 1) * step);
    let sum = 0;
    for (; j < end; j++) sum += blocks[Math.floor(j / size)][j % size];
    header.setInt16(44 + i * 2, Math.max(-32768, Math.min(32767, Math.round(sum * 32768 / (end - start)))), true);
  }
  let data = '';
  for (let i = 0; i < wav.length; i += 12288) data += btoa(String.fromCharCode(...wav.subarray(i, i + 12288)));
  return data;
}
export function attachments({ root, picker, list, upload, changed = () => {}, error, onPreview }) {
  const buckets = new Map();
  let curKey = 'default', items = [];
  buckets.set(curKey, items);
  const render = () => {
    let imgIdx = 0;
    list.replaceChildren(...items.map(item => {
      const row = document.createElement('span'); row.className = item.preview ? 'attachment attachment-img' : 'attachment';
      if (item.preview) {
        imgIdx += 1;
        const label = `Image ${imgIdx}`, open = document.createElement('button');
        open.type = 'button'; open.className = 'att-open'; open.textContent = label;
        open.title = `${label} — ${item.file.name || 'Photo'} (Click to view)`;
        if (onPreview) open.onclick = () => onPreview(item.preview, item.file.name || 'Photo');
        row.append(open);
      } else row.append(document.createTextNode(item.file.name));
      const remove = document.createElement('button'); remove.type = 'button'; remove.className = 'att-x'; remove.textContent = '×'; remove.ariaLabel = `Remove ${item.file.name}`;
      remove.onclick = e => { e?.stopPropagation?.(); items = items.filter(x => x !== item); buckets.set(curKey, items); if (item.preview) URL.revokeObjectURL(item.preview); render(); };
      row.append(remove); return row;
    })); changed();
  };
  const addTo = (key, files) => {
    const target = buckets.get(key) || [];
    for (const file of files) {
      if (file.size > MAX_ATTACHMENT) { error(`${file.name}: attachments must be 25 MB or smaller`); continue; }
      target.push({ file, preview: file.type.startsWith('image/') ? URL.createObjectURL(file) : null });
    }
    buckets.set(key, target);
    if (key === curKey) { items = target; render(); }
  };
  const add = files => addTo(curKey, files);
  picker.onchange = () => { add(picker.files); picker.value = ''; };
  root.addEventListener('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
  root.addEventListener('drop', e => { if (e.dataTransfer?.files.length) { e.preventDefault(); add(e.dataTransfer.files); } });
  root.addEventListener('paste', e => { const cd = e.clipboardData, files = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean); if (files.length) { e.preventDefault(); add(files); } });
  return {
    get count() { return items.length; },
    switchKey(key) { curKey = String(key || 'default'); items = buckets.get(curKey) || []; buckets.set(curKey, items); render(); },
    snapshot: () => [...items],
    async text(batch) {
      const paths = [];
      for (const item of batch) {
        if (!item.path) {
          const data = await new Promise((resolve, reject) => { const reader = new FileReader(); reader.onload = () => resolve(reader.result.split(',')[1]); reader.onerror = () => reject(new Error(`Couldn't read ${item.file.name}`)); reader.readAsDataURL(item.file); });
          const result = await upload(item.file.name, data); if (!result.path) throw new Error(`Couldn't upload ${item.file.name}`); item.path = result.path;
        }
        paths.push(`Attachment: ${item.path}`);
      }
      return paths.join('\n');
    },
    clear(batch, key = curKey) { const target = buckets.get(key) || []; for (const item of batch) if (item.preview) URL.revokeObjectURL(item.preview); const next = target.filter(x => !batch.includes(x)); buckets.set(key, next); if (key === curKey) { items = next; render(); } },
    restore(batch, key = curKey) { addTo(key, batch.map(x => x.file)); },
  };
}

export const LEARN_EXCLUSIONS = [{ id: 'photos', title: 'Photos' }, { id: 'finances', title: 'Finances' }, { id: 'messages', title: 'Private messages' }, { id: 'public_web', title: 'Public web' }];
export const factDomain = (section, _key, category = '') => section === 'contacts' || section === 'playbooks' ? section : (String(category || '').trim().toLowerCase() || 'general');

export function personalAuditCardHtml(open, excluded, focus, esc, ai = {}) {
  if (!open) return '';
  const excl = new Set(Array.isArray(excluded) ? excluded : []);
  const exBtns = LEARN_EXCLUSIONS.map(x => `<button type="button" class="rules-pill${excl.has(x.id) ? ' on' : ''}" onclick="toggleLearnExclude('${x.id}')" style="${excl.has(x.id) ? 'text-decoration:line-through;opacity:.85' : ''}">${esc(x.title)}</button>`).join('');
  const provs = (ai.providers || []).filter(p => p.signed_in);
  const pList = provs.length ? provs : (ai.providers || []);
  const curP = ai.provider || pList.find(p => p.default)?.id || pList[0]?.id || '';
  const models = (ai.models?.[curP] || []);
  const curM = ai.model || pList.find(p => p.id === curP)?.default_model || models[0] || '';
  const effList = ai.efforts?.[curP]?.[curM] || ai.efforts?.[curP]?.['*'] || ['low', 'medium', 'high'];
  const curE = effList.includes(ai.effort) ? ai.effort : (effList.at(-1) || 'high');
  const effOpts = effList
    .map(e => `<button type="button" class="rules-pill${e === curE ? ' on' : ''}" onclick="setLearnAi('effort','${esc(e)}')">${esc(e === 'xhigh' ? 'Extra high' : e[0].toUpperCase() + e.slice(1))}</button>`).join('');
  const aiPick = pList.length
    ? `<div style="display:flex;gap:6px;flex-wrap:wrap;margin:8px 0 0">${pList.map(p => `<button type="button" class="rules-pill${p.id === curP ? ' on' : ''}" onclick="setLearnAi('provider','${esc(p.id)}')">${esc(p.label || p.id)}</button>`).join('')}`
      + (models.length ? models.slice(0, 4).map(m => `<button type="button" class="rules-pill${m === curM ? ' on' : ''}" onclick="setLearnAi('model','${esc(m)}')">${esc(m)}</button>`).join('') : '')
      + `${effOpts}</div>`
    : '';
  const syncOn = ai.continuous !== false;
  return `<div class="card" style="padding:16px;margin-bottom:12px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:10px"><b>Index My Life</b><button type="button" class="rules-pill${syncOn ? ' on' : ''}" onclick="toggleIndexContinuous(${!syncOn})" style="margin-left:auto">${syncOn ? 'Continuous sync: On' : 'Continuous sync: Off'}</button><button type="button" class="x" onclick="toggleLearn()" aria-label="Close">✕</button></div><div style="display:flex;align-items:center;gap:6px;flex-wrap:wrap;margin:0 0 10px"><small style="color:var(--faint)">Exclude:</small>${exBtns}</div><input id="learn-focus" value="${esc(focus)}" placeholder="Focus or extra exclusions…" oninput="setLearnFocus(this.value)" style="width:100%;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${aiPick}<p style="margin:8px 0 0;font-size:var(--t-meta);color:var(--muted)">Read-only. Account numbers, card numbers, and secrets are never stored.</p><div class="acts" style="margin-top:10px"><button type="button" class="btn primary" onclick="startLearn(this)">Start indexing</button><button type="button" class="btn" onclick="toggleLearn()">Close</button></div></div>`;
}

export function vaultSectionHtml(creds, showAdd, expanded, query, esc) {
  const form = showAdd ? `<div class="row" style="flex-direction:column;align-items:stretch;gap:8px"><div style="display:flex;gap:8px;flex-wrap:wrap"><input id="cred-site" placeholder="Website (e.g. github.com)" autocomplete="off" style="flex:1;min-width:160px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><input id="cred-user" placeholder="Username or email" autocomplete="username" style="flex:1;min-width:160px;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"></div><div style="display:flex;gap:8px"><input id="cred-pass" type="password" placeholder="Password (encrypted; never shown to agents)" autocomplete="new-password" style="flex:1;padding:7px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)"><button type="button" class="btn primary" onclick="saveCred(this)">Save login</button></div></div>` : '';
  let body = '';
  if (!expanded && !showAdd) {
    body = creds.length
      ? `<div class="row"><span>${creds.length} saved website logins in your encrypted vault — agents can sign in blindly without seeing passwords.</span><button type="button" class="btn end" onclick="setDataTab('vault')">Manage all ›</button></div>`
      : '<div class="row"><span style="color:var(--faint)">No saved website logins yet. Add a login so agents can sign in blindly without seeing your password.</span></div>';
  } else {
    const q = String(query || '').trim().toLowerCase();
    const matched = q ? creds.filter(c => `${c.site || ''} ${c.username || ''} ${c.label || ''}`.toLowerCase().includes(q)) : creds;
    const filter = creds.length ? `<div class="row"><input id="cred-find" value="${esc(query || '')}" placeholder="Filter ${creds.length} saved logins…" oninput="setCredQuery(this.value)" style="flex:1;padding:6px 10px;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)">${matched.length > 80 ? `<small style="color:var(--faint)">Showing 80 of ${matched.length}</small>` : ''}</div>` : '';
    const list = matched.slice(0, 80).map(c => c.kind === 'card'
      ? `<div class="row"><b>${esc(c.label)}</b><span>${esc(c.brand)} •••• ${esc(c.last4)}</span></div>`
      : `<div class="row"><b>${esc(c.site)}</b><span>${esc(c.username || '(no username)')}</span><details class="ov-menu end"><summary aria-label="Login actions">•••</summary><div class="ov-pop"><button type="button" class="danger" onclick="delCred(this,${JSON.stringify(c.site).replace(/"/g, '&quot;')},${JSON.stringify(c.username || '').replace(/"/g, '&quot;')})">Remove login</button></div></details></div>`).join('')
      || (!showAdd ? '<div class="row"><span style="color:var(--faint)">No matching saved logins.</span></div>' : '');
    body = filter + list;
  }
  return `<div class="label">Saved Logins<span class="count">${creds.length}</span><button type="button" class="btn end" onclick="toggleAddCred()">${showAdd ? 'Cancel' : '+ Add login'}</button></div><div class="card">${form}${body}</div>`;
}

function originFoot(o, esc) {
  const lbl = [o?.session_title, o?.source].filter((v, i, a) => v && a.indexOf(v) === i).join(' — ');
  return lbl ? `<div style="margin-top:4px;font-size:var(--t-meta);color:var(--faint)">From: ${esc(lbl)}</div>` : '';
}

function originDrawerHtml(o, esc) {
  if (!o || (!o.task_id && !o.session_title && !o.source && !o.context)) return '<div style="margin-top:8px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:var(--t-meta);color:var(--faint)">Origin recorded locally in Hive Knowledge Base.</div>';
  const bits = [o.source && `Source: ${esc(o.source)}`, o.session_title && `Session: ${esc(o.session_title)}`, o.context && `Context: ${esc(o.context)}`].filter(Boolean).map(b => `<div>${b}</div>`).join('');
  const jump = o.task_id > 0 ? `<div style="margin-top:6px"><button type="button" class="btn" onclick="event.stopPropagation();openChat(${o.task_id})">Open source session ›</button></div>` : '';
  return `<div style="margin-top:8px;padding:9px 11px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:var(--t-meta);display:flex;flex-direction:column;gap:4px">${bits}${jump}</div>`;
}

export const PENDING_STATUSES = ['open', 'queued', 'idle', 'waiting_on'];
export const STATUS_LABELS = { needs: 'Ready for you', working: 'Working', open: 'Queued', queued: 'Queued', idle: 'Paused', waiting_on: 'Waiting', done: 'Done', dropped: 'Dropped' };
export function inferredTaskProvider(t) {
  const norm = v => { const s = String(v || '').trim().toLowerCase(); return s === 'agy' ? 'antigravity' : s === 'claude-agent' ? 'claude' : s; };
  const explicit = norm(t?.provider); if (explicit) return explicit;
  const name = String(t?.agent_name || '').trim().toLowerCase();
  const hit = [['antigravity:', 'antigravity'], ['agy:', 'antigravity'], ['codex:', 'codex'], ['claude:', 'claude'], ['cursor:', 'cursor'], ['gemini:', 'gemini']].find(([p]) => name.startsWith(p));
  return hit ? hit[1] : norm(t?.agent_kind);
}
export const taskDisplayEffort = t => { const e = String(t?.agent_effort || '').trim(); return e && e !== 'default' ? e : ''; };
export const clarifyKey = t => JSON.stringify([Number(t?.id || 0), t?.clarify?.question || t?.need || '', (t?.clarify?.options || []).map(o => o?.label || '')]);
export function hasPendingApprovalFor(t, approvals = []) {
  if (!t) return false;
  if (t.has_pending_approval) return true;
  const tid = Number(t.id || 0), aid = Number(t.agent_id || 0);
  return (approvals || []).some(a => a?.status === 'pending' && ((tid > 0 && Number(a.task_id) === tid) || (aid > 0 && Number(a.agent_id) === aid)));
}
export function activeDecisionTask(sessionTask, selectedTask, byId, answeredKeys, approvals = []) {
  const t = selectedTask || sessionTask;
  if (!t || t.status !== 'needs' || !t.workspace_decision || isNeedsError(t) || hasPendingApprovalFor(t, approvals)) return null;
  const ctid = Number(t.clarify?.task_id || 0);
  if (ctid > 0 && ctid !== Number(t.id)) return null;
  return answeredKeys?.get(Number(t.id)) === clarifyKey(t) ? null : t;
}
const normProjPath = s => String(s || '').trim().replace(/^folder:/i, '').replace(/\\/g, '/').replace(/\/+$/, '');
export function findProjectMeta(rawProj, projects = []) {
  const raw = String(rawProj || '').trim();
  if (!raw || !Array.isArray(projects) || !projects.length) return null;
  const low = raw.toLowerCase(), np = normProjPath(raw), npl = np.toLowerCase();
  for (const p of projects) {
    if (!p) continue;
    const slug = String(p.slug || '').trim(), nm = String(p.title || p.name || '').trim();
    if ((slug && slug.toLowerCase() === low) || (nm && nm.toLowerCase() === low)) return p;
    for (const cand of [p.path, p.vm_path, p.vmPath]) { const pp = normProjPath(cand); if (pp && pp.toLowerCase() === npl) return p; }
  }
  if (/^(?:\/|~\/|[a-zA-Z]:\/)/.test(np) || np.includes('/')) {
    let best = null, bestLen = 0;
    for (const p of projects) if (p) for (const cand of [p.path, p.vm_path, p.vmPath]) { const pp = normProjPath(cand).toLowerCase(); if (pp && npl.startsWith(`${pp}/`) && pp.length > bestLen) { best = p; bestLen = pp.length; } }
    if (best) return best;
    const base = np.split('/').filter(Boolean).pop()?.toLowerCase() || '';
    if (base) {
      const baseSlug = base.replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
      const hits = projects.filter(p => p && ((String(p.slug || '').trim().toLowerCase() === base || String(p.slug || '').trim().toLowerCase() === baseSlug) || [p.path, p.vm_path, p.vmPath].some(x => (normProjPath(x).split('/').filter(Boolean).pop()?.toLowerCase() || '') === base)));
      if (hits.length === 1) return hits[0];
    }
  }
  return null;
}
export function createOptimisticReadGuard() {
  const reads = new Map(), unreads = new Map(), projectClears = new Map();
  let seq = 0;
  return {
    markRead(item, now = Date.now(), serverNow = 0) {
      if (!item?.id) return 0;
      const id = Number(item.id), wall = Number(now) || Date.now(), srvBase = Math.max(Number(item.updated) || 0, Number(serverNow) || 0);
      const ts = srvBase > 0 ? srvBase : Math.max(wall, 1), tok = ++seq;
      item.reviewed_at = ts; item.checked_at = Math.max(Number(item.checked_at) || 0, ts); item.unread_updates = 0;
      unreads.delete(id); reads.set(id, { ts, at: wall, tok });
      return tok;
    },
    confirmRead(id, reviewedAt, tok) {
      const rec = reads.get(Number(id)), rv = Number(reviewedAt) || 0;
      if (rec && rv > 0 && (tok == null || rec.tok === tok)) rec.ts = Math.max(rec.ts, rv);
    },
    markUnread(item, now = Date.now(), projects = null) {
      if (!item?.id) return 0;
      const id = Number(item.id), tok = ++seq;
      item.reviewed_at = 0; reads.delete(id); unreads.set(id, { at: Number(now) || Date.now(), tok });
      projectClears.delete('*');
      const pm = findProjectMeta(item.project, projects), key = String(pm?.slug || item.project || '').trim().toLowerCase();
      if (key) projectClears.delete(key);
      return tok;
    },
    markProjectCleared(projectKey, now = Date.now(), serverNow = 0, projects = null) {
      const raw = String(projectKey || '').trim(), pm = raw && raw !== '*' ? findProjectMeta(raw, projects) : null;
      const key = !raw || raw === '*' ? '*' : String(pm?.slug || raw).trim().toLowerCase();
      const tok = ++seq;
      projectClears.set(key, { ts: Math.max(Number(serverNow) || 0, 0), at: Number(now) || Date.now(), tok });
      if (Array.isArray(projects)) {
        for (const p of projects) if (p && typeof p.unread_done_count === 'number' && (key === '*' || String(p.slug || '').toLowerCase() === key)) p.unread_done_count = 0;
      }
      return tok;
    },
    clear(id, tok) {
      const num = Number(id), r = reads.get(num), u = unreads.get(num);
      if (r && (tok == null || r.tok === tok)) reads.delete(num);
      if (u && (tok == null || u.tok === tok)) unreads.delete(num);
    },
    reconcile(tasks, now = Date.now(), projects = null) {
      if (!reads.size && !unreads.size && !projectClears.size) return;
      const wall = Number(now) || Date.now(), ids = new Set((tasks || []).map(t => Number(t.id)));
      for (const [id, rec] of reads) if (!ids.has(id) || wall - rec.at > 30000) reads.delete(id);
      for (const [id, rec] of unreads) if (!ids.has(id) || wall - rec.at > 30000) unreads.delete(id);
      for (const [k, rec] of projectClears) if (wall - rec.at > 30000) projectClears.delete(k);
      const deltas = new Map(), allowedUnread = new Map(), hasProjs = Array.isArray(projects) && projects.length > 0;
      for (const t of tasks || []) {
        const id = Number(t.id), rec = reads.get(id), countedDone = t.status === 'done' && t.assignee !== 'owner' && !t.is_subagent;
        const serverUnread = isPanelTaskUnread(t), pm = countedDone && hasProjs ? findProjectMeta(t.project, projects) : null;
        if (rec) {
          if ((Number(t.reviewed_at) > 0 && Number(t.reviewed_at) >= Number(t.updated)) || Number(t.updated) > rec.ts) reads.delete(id);
          else {
            t.reviewed_at = Math.max(Number(t.reviewed_at) || 0, rec.ts); t.checked_at = Math.max(Number(t.checked_at) || 0, rec.ts); t.unread_updates = 0;
            if (pm && serverUnread) deltas.set(pm, (deltas.get(pm) || 0) - 1);
          }
        } else if (unreads.has(id)) {
          if (!Number(t.reviewed_at)) unreads.delete(id);
          else { t.reviewed_at = 0; if (pm && !serverUnread) deltas.set(pm, (deltas.get(pm) || 0) + 1); }
          if (pm) allowedUnread.set(pm, (allowedUnread.get(pm) || 0) + 1);
        } else if (pm && projectClears.size && serverUnread) {
          const clr = projectClears.get(String(pm.slug || '').toLowerCase()) || projectClears.get('*');
          if (clr && Number(t.updated) > clr.ts) allowedUnread.set(pm, (allowedUnread.get(pm) || 0) + 1);
        }
      }
      if (!hasProjs) return;
      for (const [pm, delta] of deltas) if (typeof pm.unread_done_count === 'number') pm.unread_done_count = Math.max(0, pm.unread_done_count + delta);
      if (projectClears.size) {
        for (const pm of projects) {
          if (!pm || typeof pm.unread_done_count !== 'number' || pm.unread_done_count <= 0) continue;
          if (projectClears.has(String(pm.slug || '').toLowerCase()) || projectClears.has('*')) pm.unread_done_count = Math.max(0, Math.min(pm.unread_done_count, allowedUnread.get(pm) || 0));
        }
      }
    },
  };
}
export function decorateTaskWorkspaceHtml(html, inspected, pTasks, esc) {
  let out = String(html || '').replace(/<i class="pill waiting_on">(?:Open|Waiting)<\/i>/, '<i class="pill waiting_on">◷ Up next</i>').replace(/>Keep(?:ing)? unread<\/button>/g, '>Mark read</button>');
  if (inspected?.status === 'waiting_on' && !out.includes('>In progress<')) out = out.replace('In progress — updates will appear here.', 'Up next — starts automatically once its prerequisite finishes.');
  return out;
}
export const isNeedsError = task => task?.status === 'waiting_on' ? false : (task?.needs_is_error === true || (task?.status === 'queued' && !!task?.why));

export function reconcileLogDelivery(rows, deliveryState) {
  if (!Array.isArray(rows) || !deliveryState || typeof deliveryState !== 'object') return false;
  const queuedFromAt = Number(deliveryState.queued_from_at || 0), deliveredThroughId = Number(deliveryState.delivered_through_id || 0);
  const settled = String(deliveryState.settled_delivery || ''), isExternal = settled.length > 0;
  let changed = false;
  for (const r of rows) {
    if (!r || r.who !== 'owner') continue;
    const stillQueued = queuedFromAt > 0 && Number(r.at || 0) >= Math.max(0, queuedFromAt - 500) && (isExternal || Number(r.id || 0) > deliveredThroughId);
    const want = stillQueued ? 'queued' : settled;
    if (String(r.delivery || '') !== want) { if (want) r.delivery = want; else delete r.delivery; changed = true; }
  }
  return changed;
}

export function isProviderError(task) {
  if (!isNeedsError(task)) return false;
  const combined = `${task?.why || ''} ${task?.need || ''}`.toLowerCase();
  return !['completion check', 'missing workspace', 'stale workspace', 'anti-bloat', 'unverified edit', 'unrecovered failure', 'protected path', 'check_cmd failed', 'not a model or quota issue'].some(k => combined.includes(k));
}

export function rendersDecisionInline({ pane, hasCanvas = false, openPanelTaskId = 0, inFocusSummary = false, webReplyOpen = false } = {}) {
  if (pane !== 'dashboard') return false;
  return Boolean(openPanelTaskId) || Boolean(inFocusSummary) || Boolean(webReplyOpen) || !hasCanvas;
}

export function decisionHtml(task, selected, esc) {
  const prompt = task.clarify?.question || task.need || task.why || task.title, nc = 'white-space:normal;overflow:visible;text-overflow:clip;overflow-wrap:anywhere';
  const why = task.why && !prompt.toLowerCase().includes(task.why.slice(0,24).toLowerCase()) ? `<div>${esc(task.why)}</div>` : '';
  const options = (task.clarify?.options || []).map((o,i) =>
    `<button type="button" data-option="${i}" aria-pressed="${selected === i}" style="width:100%;${nc}"><b style="${nc}">${esc(o.label)}</b>${o.detail ? `<small style="${nc}">${esc(o.detail)}</small>` : ''}${o.recommended ? '<small class="rec">Recommended</small>' : ''}</button>`);
  return `<strong>${esc(prompt)}</strong>${why}${options.length ? `<div class="decision-options" style="display:flex;flex-direction:column;gap:8px;margin-top:10px">${options.join('')}</div>` : ''}`;
}

export function inlineDecisionCardHtml(task, selected, esc) {
  if (!task) return '';
  const lbl = task.clarify?.options?.length ? 'Waiting on your decision' : 'Waiting on your reply';
  return `<section id="inline-decision" class="inline-decision" data-task-id="${Number(task.id || 0)}" aria-label="${lbl}"><div class="inline-dec-eyebrow"><i class="dot" aria-hidden="true"></i><span>${lbl}</span></div>${decisionHtml(task, selected, esc)}</section>`;
}

export function selectedChoiceChipHtml(task, selectedIndex, esc) {
  const opt = Number.isInteger(selectedIndex) ? task?.clarify?.options?.[selectedIndex] : null;
  if (!opt) return '';
  return `<div class="selected-choice-bar"><span class="sc-dot" aria-hidden="true">✓</span><span class="sc-txt">Selected: <b>${esc(opt.label)}</b></span><button type="button" class="sc-clear" data-clear-choice="1" aria-label="Clear selection">✕</button></div>`;
}

export function clarifyNeedsHtml(task, summary, esc, providers = [], inActivity = false) {
  const isErr = isNeedsError(task);
  if (isErr) {
    const body = `<div>${esc(summary)}</div>`;
    if (task?.agent_role !== 'external' && Array.isArray(providers) && providers.length) {
      const current = inferredTaskProvider(task);
      if (!isProviderError(task)) {
        return `${body}<div class="acts" style="margin-top:8px;flex-wrap:wrap"><button type="button" class="btn primary" onclick="switchTaskProvider(${task.id},${JSON.stringify(current || providers[0].id).replace(/"/g, '&quot;')})">Resume task</button></div>`;
      }
      const choices = [...providers].sort((a, b) => Number(b.id === current) - Number(a.id === current));
      const btns = choices.map(p => {
        const label = esc(p.label || p.id);
        const action = p.id === current ? `Retry with ${label}` : `Switch to ${label} &amp; retry`;
        return `<button type="button" class="btn${p.id === current ? ' primary' : ''}" onclick="switchTaskProvider(${task.id},${JSON.stringify(p.id).replace(/"/g, '&quot;')})">${action}</button>`;
      }).join('');
      return `${body}<div class="acts" style="margin-top:8px;flex-wrap:wrap">${btns}</div>`;
    }
    return body;
  }
  const opts = task?.clarify?.options, brief = String(task?.need || summary || '').trim();
  const body = `<div style="white-space:normal;overflow-wrap:anywhere">${esc(brief)}</div>`, acts = [];
  if (inActivity && task?.has_view) acts.push(`<button type="button" class="btn primary" onclick="setPane('dashboard')">Choose in Workspace ›</button>`);
  if (Array.isArray(opts) && opts.length) {
    for (const [i, o] of opts.entries()) {
      acts.push(`<button type="button" class="btn${o.recommended && !inActivity ? ' primary' : ''}" onclick="answerClarify(${task.id},${i})" title="${esc(o.detail || o.label)}">${esc(o.label)}</button>`);
    }
  }
  return acts.length ? `${body}<div class="acts" style="margin-top:8px;flex-wrap:wrap">${acts.join('')}</div>` : body;
}

export const RULE_SORTS = [['default', 'Default'], ['shown', 'Most shown'], ['acked', 'Most acked'], ['noise', '0-ack noise'], ['unused', 'Unused'], ['failed', 'Failed'], ['newest', 'Newest']];
export function sortRules(list, mode = 'default') {
  return [...(list || [])].sort((a, b) => {
    const ea = Math.max(Number(a.exposures || 0), Number(a.hits || 0)), eb = Math.max(Number(b.exposures || 0), Number(b.hits || 0));
    const aa = Number(a.acks || 0), ab = Number(b.acks || 0), fa = Number(a.fails || 0), fb = Number(b.fails || 0);
    if (mode === 'shown') return (eb - ea) || (ab - aa);
    if (mode === 'acked') return (ab - aa) || (eb - ea);
    if (mode === 'noise') { const na = aa === 0 && a.enforcement_mode !== 'negative_guardrail' ? ea : -1, nb = ab === 0 && b.enforcement_mode !== 'negative_guardrail' ? eb : -1; return (nb - na) || (Number(b.overrides || 0) - Number(a.overrides || 0)); }
    if (mode === 'unused') return ((eb === 0 && ab === 0 ? 1 : 0) - (ea === 0 && aa === 0 ? 1 : 0)) || (b.id - a.id);
    if (mode === 'failed') return (fb - fa) || (Number(b.overrides || 0) - Number(a.overrides || 0));
    if (mode === 'newest') return b.id - a.id;
    return a.id - b.id;
  });
}

export function usageHistoryHtml(events, loading, now, ago, esc) {
  if (loading && (!events || !events.length)) return '<div style="margin-top:6px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:var(--t-meta);color:var(--faint)">Loading usage history…</div>';
  if (!events || !events.length) return '<div style="margin-top:6px;padding:8px 10px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font-size:var(--t-meta);color:var(--faint)">No detailed usage context recorded yet.</div>';
  const rows = events.slice(0, 20).map(ev => {
    const kind = (ev.kind === 'influenced' || ev.kind === 'influence') ? 'ack' : (ev.kind || 'shown');
    const cls = kind === 'ack' || kind === 'check' ? ' good' : kind === 'fail' ? ' fail' : '';
    const title = ev.session_title || (ev.task_id > 0 ? 'Session' : ev.trigger || 'Context');
    const meta = [ev.trigger, ev.at > 0 ? ago(now, ev.at) : ''].filter(Boolean).join('  ');
    const diff = ev.default_action || ev.changed_to ? `<div style="font-size:var(--t-meta);color:var(--honey);margin-top:2px">Would have: ${esc(ev.default_action)} → Changed to: ${esc(ev.changed_to)}</div>` : (ev.note ? `<div style="font-size:var(--t-meta);color:var(--muted);margin-top:2px">${esc(ev.note)}</div>` : '');
    const jump = ev.task_id > 0 ? `<button type="button" class="btn end" onclick="event.stopPropagation();openChat(${ev.task_id})">Open session ›</button>` : '';
    return `<div style="display:flex;gap:8px;align-items:flex-start"><i class="badge${cls}">${esc(kind)}</i><div style="flex:1;min-width:0"><div style="font-size:var(--t-meta)"><b>${esc(title)}</b>${meta ? ` <small style="color:var(--faint)">— ${esc(meta)}</small>` : ''}</div>${diff}</div>${jump}</div>`;
  }).join('');
  return `<div style="margin-top:6px;padding:9px 11px;border-radius:8px;background:var(--bg);border:1px solid var(--line);display:flex;flex-direction:column;gap:6px">${rows}</div>`;
}

export function usageDrawerHtml(rule, events, loading, now, ago, scopeName, esc) {
  if (!rule) return '';
  const exp = Math.max(Number(rule.exposures || 0), Number(rule.hits || 0)), acks = Number(rule.acks || 0);
  const body = usageHistoryHtml(events, loading, now, ago, esc);
  return `<div style="position:fixed;inset:0;z-index:40;background:rgba(0,0,0,.45)" onclick="toggleUsage('rule',${rule.id})"></div><aside style="position:fixed;top:0;right:0;bottom:0;z-index:41;width:min(460px,92vw);background:var(--surface);border-left:1px solid var(--line);padding:18px;display:flex;flex-direction:column;gap:10px;overflow:auto"><div style="display:flex;align-items:center;gap:8px"><i class="badge">${esc(scopeName(rule.scope || ''))}</i><i class="badge${acks > 0 ? ' good' : ''}">${acks} ack${acks === 1 ? '' : 's'} / ${exp} shown</i><button type="button" class="btn end" onclick="overrideRule(this,${rule.id})">Not useful</button><button type="button" class="x" onclick="toggleUsage('rule',${rule.id})" aria-label="Close">✕</button></div><p style="margin:0;font-size:var(--t-body);line-height:1.5">${esc(rule.text || '')}</p>${body}</aside>`;
}

export function influenceMsgHtml(r, esc) {
  let d = null; try { d = JSON.parse(r.text || ''); } catch {}
  const items = (Array.isArray(d?.items) ? d.items : (Array.isArray(d?.influences) ? d.influences : []))
    .filter(i => i && (String(i.default_action || '').trim() || String(i.changed_to || '').trim()));
  if (!items.length) return '';
  const rows = items.map(i => {
    const isMem = String(i.kind || '').toLowerCase() === 'memory';
    const title = String(i.title || '').trim() || (isMem ? 'Knowledge Base' : 'Rule');
    const target = isMem ? 'hive://knowledge?tab=facts' : 'hive://settings?tab=rules';
    const def = String(i.default_action || '').trim(), chg = String(i.changed_to || '').trim();
    const diff = [
      def ? `<span style="color:var(--muted)">Would have:</span> ${esc(def)}` : '',
      chg ? `<span style="color:var(--honey)">${def ? '→ ' : ''}Changed to:</span> ${esc(chg)}` : '',
    ].filter(Boolean).join(' ');
    const openLink = `<a href="${target}" onclick="event.preventDefault();openHiveTarget('${target}')" style="flex:none;margin-left:auto;font:500 var(--t-meta)/1.3 var(--sans);color:var(--link);text-decoration:none;white-space:nowrap">Open ›</a>`;
    return `<div style="padding:7px 9px;border-radius:8px;background:var(--bg);border:1px solid var(--line);font:var(--t-meta)/1.45 var(--sans);white-space:normal;overflow:visible;display:flex;flex-direction:column;gap:3px"><div style="display:flex;align-items:baseline;gap:6px;font:var(--t-meta)/1.4 var(--sans);white-space:normal;overflow:visible"><i class="badge warn">${isMem ? 'Memory' : 'Rule'}</i><b style="color:var(--fg);font-weight:600;min-width:0;overflow-wrap:anywhere">${esc(title)}</b>${openLink}</div>${diff ? `<div style="font:var(--t-meta)/1.45 var(--sans);color:var(--fg);white-space:normal;overflow:visible">${diff}</div>` : ''}</div>`;
  }).join('');
  return `<details class="steps" style="margin:4px 0 8px"><summary style="color:var(--honey)">Adjusted by ${items.length} ${items.length === 1 ? 'rule/memory' : 'rules & memories'}</summary><div style="display:flex;flex-direction:column;gap:6px;padding-top:6px;white-space:normal;overflow:visible">${rows}</div></details>`;
}

export function auditPlanHtml(p, esc) {
  if (!p) return '';
  const loc = p.total_loc >= 1000 ? `${(p.total_loc / 1000).toFixed(1)}k` : String(p.total_loc || 0);
  const steps = (p.steps || []).map((st, i) => `<label class="row session" style="cursor:pointer;padding:8px 10px"><input type="checkbox"${st.enabled ? ' checked' : ''} onchange="toggleAuditStep(${i})"><span><strong>${esc(st.title)}</strong><small>${esc(st.detail)}</small></span></label>`).join('');
  return `<div class="card" style="padding:16px"><div style="display:flex;align-items:center;gap:8px;margin-bottom:10px"><b>Codebase Audit Plan — ${esc(p.name)}</b><button type="button" class="x end" onclick="dismissAudit()" aria-label="Close">✕</button></div><div style="display:flex;flex-wrap:wrap;gap:12px;font-size:var(--t-meta);color:var(--muted);margin-bottom:10px"><span>${p.code_files} files</span><span>${loc} LOC</span><span>${p.git_commits} commits</span><span>${p.test_files} tests (${p.has_property_tests ? 'property tests present' : '0 property tests'})</span><span>${(p.hotspots || []).length} hotspots</span><span>${p.findings_total || 0} flags</span></div>${steps}<div class="acts" style="margin-top:12px"><button type="button" class="btn primary" onclick="startAudit(this)">Start audit</button><button type="button" class="btn" onclick="dismissAudit()">Close</button></div></div>`;
}

export function managerBtnHtml(health) {
  const n = health?.open_decisions?.length || 0;
  return `<button type="button" class="btn" onclick="toggleManager()">${n ? `Manager (${n})` : 'Manager'}</button>`;
}

export function knowledgeManagerHtml(health, open, sec, busy, scopeName, esc) {
  if (!open) return '';
  const rr = health?.rules || {}, mm = health?.memories || {}, decs = health?.open_decisions || [], arch = health?.archived || {}, res = health?.research_backing || [];
  const archList = [
    ...(arch.rules || []).slice(0, 12).map(r => ({ kind: 'rule', id: r.id, title: r.text || 'Rule' })),
    ...(arch.memories || []).slice(0, 15).map(m => ({ kind: 'memory', id: m.id, title: `${String(m.key || '').replace(/_/g, ' ')}: ${m.value || ''}` })),
    ...(arch.objects || []).slice(0, 10).map(o => ({ kind: 'object', id: o.id, title: `${o.kind || 'item'}: ${o.title || '#' + o.id}` })),
  ];
  const stats = `${rr.active || 0} rules, ${mm.active || 0} memories, ${(rr.archived || 0) + (mm.archived || 0)} archived`;
  const decHtml = decs.map(d => {
    const dt = d.data || {};
    const opts = Array.isArray(dt.options) && dt.options.length ? dt.options
      : dt.decision_kind === 'specialist_proposal' ? [{ choice: 'create_specialist', label: 'Create specialist (Recommended)', recommended: true }, { choice: 'dismiss', label: 'Not now' }]
      : dt.decision_kind === 'rule_scope' ? [{ choice: 'narrow', label: `Narrow to ${dt.proposed_project || 'project'} (Recommended)`, recommended: true }, { choice: 'keep_global', label: 'Keep global' }]
      : dt.decision_kind === 'proposed_rule' ? [{ choice: 'approve', label: 'Add rule (Recommended)', recommended: true }, { choice: 'dismiss', label: 'Not now' }]
      : [{ choice: 'keep_newer', label: 'Keep newer (Recommended)', recommended: true }, { choice: 'keep_older', label: 'Keep older' }, { choice: 'keep_both', label: 'Keep both' }, { choice: 'dismiss', label: 'Dismiss' }];
    const btns = opts.map(o => `<button type="button" class="btn${o.recommended ? ' primary' : ''}" onclick="resolveDecision(${d.id},'${esc(o.choice)}')">${esc(o.label || o.choice)}</button>`).join('')
      + (opts.some(o => o.choice === 'dismiss' || o.choice === 'ignore') ? '' : `<button type="button" class="btn" onclick="resolveDecision(${d.id},'dismiss')">Dismiss</button>`);
    return `<div style="padding:10px 0;border-top:1px solid var(--line);display:flex;flex-direction:column;gap:5px"><div style="display:flex;gap:6px;align-items:center"><b>${esc(d.title || '')}</b>${d.scope ? `<i class="badge">${esc(scopeName(d.scope))}</i>` : ''}${dt.urgent ? '<i class="badge warn">urgent</i>' : ''}</div>${dt.summary ? `<div style="font-size:var(--t-meta);color:var(--muted)">${esc(dt.summary)}</div>` : ''}<div class="acts">${btns}</div></div>`;
  }).join('');
  const archHtml = sec === 'archived' && archList.length ? `<div style="padding-top:8px;border-top:1px solid var(--line);display:flex;flex-direction:column;gap:5px">${archList.slice(0, 15).map(a => `<div style="display:flex;gap:8px;align-items:center"><i class="badge">${esc(a.kind)}</i><span style="flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:var(--t-meta);color:var(--muted)">${esc(a.title)}</span><button type="button" class="btn" onclick="restoreArchived('${a.kind}',${a.id})">Restore</button></div>`).join('')}</div>` : '';
  const resHtml = sec === 'research' && res.length ? `<div style="padding-top:8px;border-top:1px solid var(--line);display:flex;flex-direction:column;gap:8px">${res.map(r => `<div><b style="font-size:var(--t-meta)">${esc(r.area || '')}</b><div style="font-size:var(--t-meta);color:var(--muted);margin-top:2px">${esc(r.summary || '')}</div>${r.sources?.length ? `<div style="font-size:var(--t-meta);color:var(--faint);margin-top:2px;font-family:var(--mono)">${esc(r.sources.join(', '))}</div>` : ''}</div>`).join('')}</div>` : '';
  const toggles = `<div class="acts">${archList.length ? `<button type="button" class="btn" onclick="toggleManagerSec('archived')">${sec === 'archived' ? 'Hide' : 'Archived & Undo'} (${archList.length})</button>` : ''}${res.length ? `<button type="button" class="btn" onclick="toggleManagerSec('research')">${sec === 'research' ? 'Hide' : 'Research backing'} (${res.length})</button>` : ''}</div>`;
  return `<div class="card" style="padding:14px;margin-bottom:12px;display:flex;flex-direction:column;gap:8px"><div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap"><b>Ambient Manager</b><small style="color:var(--faint)">${esc(stats)}</small><button type="button" class="btn end" ${busy ? 'disabled' : ''} onclick="runConsolidation()">${busy ? 'Running…' : 'Run consolidation'}</button></div>${decHtml}${toggles}${archHtml}${resHtml}</div>`;
}

export function normalizeMemoryFacts(mem) {
  const out = [];
  const tel = x => ({ memId: Number(x.id || 0), exposures: Number(x.exposures || 0), acks: Number(x.acks || 0), utility: Number(x.utility || 0) });
  for (const x of (mem?.profile || [])) {
    if (!x?.key || x.key === 'chat.selection' || String(x.key).startsWith('ledger:')) continue;
    const domain = factDomain('facts', x.key, x.category);
    out.push({ id: `f:${x.key}`, section: 'facts', category: x.category || domain, domain, key: x.key.replace(/_/g, ' '), value: x.value || '', origin: x.origin || null, ...tel(x) });
  }
  for (const x of (mem?.contacts || [])) {
    const val = [x.relation, x.email, x.phone, x.org, x.notes].filter(Boolean).join(', ');
    out.push({ id: `c:${x.id || x.name}`, section: 'contacts', category: 'contacts', domain: 'contacts', key: x.name || '', value: val, origin: x.origin || null, ...tel(x) });
  }
  for (const x of (mem?.playbooks || [])) {
    out.push({ id: `p:${x.id || x.host}`, section: 'playbooks', category: 'playbooks', domain: 'playbooks', key: x.title || x.host || '', value: x.steps || '', origin: x.origin || null, ...tel(x) });
  }
  return out;
}

export function knowledgePageHtml({ mem, objects, kinds, creds, tab, kbSubTab, query, openId, learnOpen, learnSteps, learnFocus, learnAi, addCredOpen, credQuery, health, managerOpen, managerSec, managerBusy, usageKey, usageCache, usageLoading, now, ago, scopeName, esc }) {
  const facts = normalizeMemoryFacts(mem), q = String(query || '').trim().toLowerCase();
  const learnCard = personalAuditCardHtml(learnOpen, learnSteps, learnFocus, esc, { ...(learnAi || {}), continuous: health?.index_life?.enabled ?? true });
  const backBar = `<div class="rules-bar" style="margin-bottom:10px"><button type="button" class="btn" onclick="setDataTab('kb_view')">← Back to Knowledge Base</button><span class="end" style="display:flex;gap:6px"><button type="button" class="btn" onclick="toggleLearn()">Index My Life</button></span></div>${learnCard}`;
  const topBar = tab === 'kb_view' ? learnCard : backBar;
  const factRow = f => {
    const open = openId === f.id, uKey = f.memId > 0 ? `memory:${f.memId}` : '', uOpen = uKey && usageKey === uKey;
    const lbl = f.acks > 0 ? `${f.acks} ack${f.acks === 1 ? '' : 's'} / ${f.exposures} shown` : `${f.exposures} shown`;
    const util = (f.acks > 0 || f.exposures > 0) ? `<button type="button" class="ref-pill${uOpen ? ' on' : ''}" onclick="event.stopPropagation();toggleUsage('memory',${f.memId})" title="Inspect usage">${esc(lbl)}</button>` : '';
    return `<div id="${esc(f.id)}" class="row" style="cursor:pointer;flex-direction:column;align-items:stretch;gap:2px" onclick="toggleKbOrigin(${JSON.stringify(f.id).replace(/"/g, '&quot;')})"><div style="display:flex;gap:14px;align-items:flex-start"><b style="min-width:150px;max-width:200px">${esc(f.key)}</b><span style="flex:1">${esc(f.value)}</span>${util}<span class="kb-row-chev${open ? ' open' : ''}" aria-hidden="true"></span></div>${originFoot(f.origin, esc)}${uOpen ? usageHistoryHtml(usageCache?.[uKey], usageLoading, now, ago, esc) : ''}${open ? originDrawerHtml(f.origin, esc) : ''}</div>`;
  };
  const objCard = o => {
    const oid = `obj:${o.id}`, open = openId === oid, orig = o.origin || o.data?._origin || null;
    if (o.kind === 'transcript') {
      const txt = String(o.data?.text || o.title || '').trim();
      return `<div class="rule-card" id="obj-${o.id}" style="cursor:pointer" onclick="toggleKbOrigin('${oid}')"><p>${esc(txt)}</p>${originFoot(orig, esc)}${open ? originDrawerHtml(orig, esc) : ''}<div class="rule-card-top"><small>${ago(now, o.updated)}</small><details class="ov-menu end" onclick="event.stopPropagation()"><summary aria-label="Transcript actions">•••</summary><div class="ov-pop"><button type="button" data-copy="${esc(txt)}" onclick="copyText(this,this.dataset.copy);this.closest('details').open=false">Copy text</button><button type="button" class="danger" onclick="delObj(this,${o.id})">Delete transcript</button></div></details></div></div>`;
    }
    const sum = o.summary || '';
    return `<div class="rule-card" id="obj-${o.id}" style="cursor:pointer" onclick="toggleKbOrigin('${oid}')"><div class="rule-card-top">${o.scope ? `<i class="badge">${esc(scopeName(o.scope))}</i>` : ''}${o.status && o.status !== 'open' ? `<i class="pill">${esc(o.status)}</i>` : ''}<details class="ov-menu end" onclick="event.stopPropagation()"><summary aria-label="Item actions">•••</summary><div class="ov-pop">${o.has_view ? `<a class="ov-link" href="/api/objects/${o.id}/view" target="_blank" rel="noopener">Open view</a>` : ''}<button type="button" class="danger" onclick="delObj(this,${o.id})">Delete item</button></div></details></div><h3>${esc(o.title || `#${o.id}`)}</h3>${sum ? `<p class="obj-sum">${esc(sum)}</p>` : ''}${originFoot(orig, esc)}${open ? originDrawerHtml(orig, esc) : ''}</div>`;
  };
  if (q) {
    const mf = facts.filter(f => `${f.key} ${f.value} ${f.origin?.source || ''} ${f.origin?.session_title || ''}`.toLowerCase().includes(q));
    const mo = objects.filter(o => `${o.title || ''} ${o.summary || ''} ${o.kind || ''} ${o.data?.text || ''} ${o.origin?.source || ''}`.toLowerCase().includes(q));
    return topBar + (mf.length ? `<div class="label">Knowledge Base matches<span class="count">${mf.length}</span></div><div class="card">${mf.map(factRow).join('')}</div>` : '') + (mo.length ? `<div class="label">Captured data matches<span class="count">${mo.length}</span></div><div class="rules-grid">${mo.map(objCard).join('')}</div>` : '') + (!mf.length && !mo.length ? '<div class="empty">No matching entries in Knowledge Base.</div>' : '');
  }
  const labelFor = id => id === 'vault' ? 'Saved Logins' : id.replace(/[_-]/g, ' ').replace(/^\w/, c => c.toUpperCase());
  if (tab === 'all') {
    const cats = [...new Set([...facts.map(f => f.domain), 'contacts', 'playbooks', 'vault'])];
    const domCards = cats.map(id => `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab(${JSON.stringify(id).replace(/"/g, '&quot;')})"><div class="rule-card-top"><b>${esc(labelFor(id))}</b><span class="count end">${id === 'vault' ? creds.length : facts.filter(f => f.domain === id).length}</span></div></button>`).join('');
    const kindCards = (kinds || []).map(k => {
      const first = objects.find(o => o.kind === k.kind), prev = first ? String(first.kind === 'transcript' ? (first.data?.text || '') : (first.title || first.summary || '')).trim().slice(0, 90) : '';
      return `<button type="button" class="rule-card" style="text-align:left;cursor:pointer" onclick="setDataTab(${JSON.stringify('obj:' + k.kind).replace(/"/g, '&quot;')})"><div class="rule-card-top"><b>${esc(k.kind === 'action_default' ? 'Action Defaults' : k.kind.replace(/[_-]/g, ' '))}</b><span class="count end">${k.count}</span></div>${prev ? `<p style="margin:6px 0 0;color:var(--muted);font-size:var(--t-meta)">${esc(prev)}</p>` : ''}</button>`;
    }).join('');
    return topBar + `<div class="label">Personal Knowledge Base</div><div class="rules-grid">${domCards}</div>` + (kindCards ? `<div class="label">Captured Data</div><div class="rules-grid">${kindCards}</div>` : '');
  }
  if (tab === 'kb_view') return topBar + `<iframe id="kb-frame" class="dash ready" src="/api/knowledge/view?tab=${encodeURIComponent(kbSubTab || 'overview')}" style="width:100%;height:calc(100vh - 96px);min-height:660px;border:0;border-radius:12px;background:var(--bg)"></iframe>`;
  if (tab === 'vault') return topBar + vaultSectionHtml(creds, addCredOpen, true, credQuery, esc);
  if (tab.startsWith('obj:')) {
    const kind = tab.slice(4), list = objects.filter(o => o.kind === kind);
    return topBar + `<div class="label">${esc(kind.replace(/[_-]/g, ' '))}<span class="count">${list.length}</span></div>` + (list.length ? `<div class="rules-grid">${list.map(objCard).join('')}</div>` : '<div class="empty">No entries yet.</div>');
  }
  const rows = facts.filter(f => f.domain === tab || f.section === tab);
  return topBar + `<div class="label">${esc(labelFor(tab))}<span class="count">${rows.length}</span></div>` + (rows.length ? `<div class="card">${rows.map(factRow).join('')}</div>` : '<div class="empty">No entries in this category yet. Click Index My Life to populate it.</div>');
}
export function autoAllowsHtml(list, esc, policies) {
  const lbl = t => ({ mac_authenticate: 'Mac admin password', delete_apple: 'Delete Apple Calendar or Reminder' })[String(t || '').trim().toLowerCase()] || String(t || '').replace(/_/g, ' ');
  if (Array.isArray(policies) && policies.length) {
    const allowedN = policies.filter(p => p.allowed).length;
    const sum = allowedN ? `Approval permissions (${allowedN} auto-allowed)` : 'Approval permissions';
    return `<details style="margin:4px 0 10px"><summary style="cursor:pointer;font-size:var(--t-meta);color:var(--muted);padding:4px 2px">${esc(sum)}</summary><div class="card" style="margin-top:6px">${policies.map(p => `<div class="row" style="padding:8px 12px;align-items:center;gap:10px"><span style="flex:1;min-width:0"><b>${esc(p.label || lbl(p.action))}</b>${p.detail ? `<small style="display:block;color:var(--faint);font-size:var(--t-meta)">${esc(p.detail)}</small>` : ''}</span>${p.configurable ? `<button type="button" class="btn" style="min-height:26px;padding:0 10px;font-size:var(--t-meta);${p.allowed ? 'border-color:var(--honey);color:var(--honey)' : ''}" onclick="setApprovalPolicy(this,${JSON.stringify(p.tool).replace(/"/g, '&quot;')},${JSON.stringify(p.action).replace(/"/g, '&quot;')},${!p.allowed})">${p.allowed ? 'Always allow' : 'Ask each time'}</button>` : `<small style="color:var(--faint);font-size:var(--t-meta);white-space:nowrap">Always asks</small>`}</div>`).join('')}</div></details>`;
  }
  if (!Array.isArray(list) || !list.length) return '';
  return `<details style="margin:4px 0 10px"><summary style="cursor:pointer;font-size:var(--t-meta);color:var(--muted);padding:4px 2px">Auto-approved permissions (${list.length})</summary><div class="card" style="margin-top:6px">${list.map(o => `<div class="row" style="padding:8px 12px;align-items:center"><span style="flex:1"><b>${esc(lbl(o.title))}</b>${o.scope ? ` <small style="color:var(--faint)">(${esc(o.scope)})</small>` : ''}</span><button type="button" class="btn" style="min-height:26px;padding:0 10px;font-size:var(--t-meta)" onclick="delObj(this,${o.id})">Ask again</button></div>`).join('')}</div></details>`;
}

export function stripPreviewHtml(html) {
  return String(html || '')
    .replace(/<\s*br\s*\/?\s*>/gi, '\n')
    .replace(/<\/\s*(?:p|div|li|tr|h[1-6])\s*>/gi, '\n')
    .replace(/<[^>]+>/g, '')
    .replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'")
    .replace(/\n{3,}/g, '\n\n').trim();
}

export function parseOutboundPreview(a, rawDetail) {
  const act = String(a?.action || '').trim().toLowerCase(), explicitHtml = String(a?.preview_html || '').trim();
  const isOut = act === 'outbound_message' || act === 'publish_action' || a?.tool === 'publish_approval' || !!explicitHtml;
  if (!isOut && !String(rawDetail || '').startsWith('{')) return null;
  let rec = '', subj = '', body = '', html = explicitHtml;
  if (String(rawDetail || '').startsWith('{')) {
    try { const o = JSON.parse(rawDetail); if (o?.format === 'outbound_preview') { rec = String(o.recipients || o.to || '').trim(); subj = String(o.subject || '').trim(); body = String(o.body || o.text || '').trim(); if (!html) html = String(o.html || '').trim(); } } catch {}
  }
  if (!rec && !subj && !body && isOut && rawDetail) {
    const lines = []; let inBody = false;
    for (const line of String(rawDetail).split(/\r?\n/)) {
      const t = line.trim(), low = t.toLowerCase();
      if (!inBody && (low.startsWith('to:') || low.startsWith('recipients:') || low.startsWith('audience:'))) rec = t.slice(t.indexOf(':') + 1).trim();
      else if (!inBody && low.startsWith('subject:')) subj = t.slice(t.indexOf(':') + 1).trim();
      else if (!inBody && low.startsWith('body:')) { inBody = true; const r = t.slice(t.indexOf(':') + 1).trim(); if (r) lines.push(r); }
      else lines.push(line);
    }
    const joined = lines.join('\n').trim();
    if (!html && /<(?:html|body|div|table|p|h[1-6]|section|article)\b/i.test(joined)) html = joined; else if (!html) body = joined;
  }
  return (rec || subj || body || html) ? { rec, subj, body, html, plainBody: body || stripPreviewHtml(html) } : null;
}
export function approvalPrimaryAction(a) {
  if (a.tool === 'human_rescue') return { label: 'I finished this', note: 'Pressing tells the agent you completed this step and to continue.' };
  const act = String(a.action || '').trim().toLowerCase(), isOut = act === 'outbound_message' || act === 'publish_action' || a.tool === 'publish_approval' || Boolean(String(a.preview_html || '').trim());
  if (isOut) return a.direct_exec ? { label: 'Send now', note: 'Sends/publishes this exact content immediately.' } : { label: 'Approve & send', note: 'Lets the agent send/publish this exact content.' };
  if (a.direct_exec) {
    const map = { restart_hive: ['Restart & Install Now', 'Runs the install script immediately and relaunches Hive (no extra agent turn).'], rename_session: ['Rename now', 'Renames this session immediately (no extra agent turn).'], install_addon: ['Install now', 'Installs this add-on immediately.'], publish_addon: ['Publish now', 'Publishes the sanitized add-on bundle to your live Marketplace immediately.'], git_push: ['Push now', 'Runs this git push immediately.'] };
    if (map[act]) return { label: map[act][0], note: map[act][1] };
    return { label: 'Run now', note: a.direct_exec_silent ? 'Runs this exact script immediately (no extra agent turn).' : 'Runs this exact script immediately, then reports the output to the agent.' };
  }
  return { label: 'Allow action', note: 'Tells the agent to proceed with this action.' };
}
export const shouldAutoMarkReadOnLeave = (task, keptUnreadSet) => !!(task && isPanelTaskUnread(task)) && !(keptUnreadSet && keptUnreadSet.has(Number(task.id)));

const diffLangSvg = p => { const c = ({ py: '#3776ab', rs: '#de6b35', swift: '#f05138', ts: '#3178c6', tsx: '#3178c6', js: '#d97706', jsx: '#d97706', mjs: '#d97706', css: '#264de4', html: '#e34f26', go: '#00add8', rb: '#cc342d', svelte: '#ff3e00', sh: '#4ade80', md: '#60a5fa', json: '#7dd3fc' })[(String(p || '').split('/').pop().split('.').pop() || '').toLowerCase()] || 'currentColor'; return `<svg class="diff-f-ico" width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="${c}" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9.5 1.5H4a1 1 0 0 0-1 1v11a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V5z"/><path d="M9.5 1.5V5H13"/></svg>`; };
const DIFF_CHEV_SVG = `<svg class="diff-chev" width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="9 18 15 12 9 6"/></svg>`;
const DIFF_PLUMBING_RE = /^(?:diff --git |index |--- |\+\+\+ |old mode |new mode |new file mode |deleted file mode |similarity index |dissimilarity index |rename from |rename to |copy from |copy to )/;
export function renderDiffOutcomeHtml(raw, esc, { iconFn } = {}) {
  const txt = String(raw || '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\r\n/g, '\n').replace(/\n$/, ''); if (!txt.trim()) return '';
  const files = []; let cur = { path: 'Changes', fb: '', lines: [] }, tAdd = 0, tDel = 0;
  const push = () => { if (cur.lines.length) files.push({ path: (cur.path === 'Changes' && cur.fb) ? cur.fb : cur.path, lines: cur.lines }); };
  for (const line of txt.split('\n')) {
    if (line.startsWith('diff --git ')) { push(); const p = line.split(' b/'); cur = { path: p.length > 1 ? p[1] : line.slice(11), fb: '', lines: [line] }; continue; }
    if (cur.path === 'Changes') { if (line.startsWith('+++ b/')) cur.path = line.slice(6).trim() || cur.path; else if (line.startsWith('+++ ') && line.slice(4).trim() !== '/dev/null') cur.path = line.slice(4).trim() || cur.path; else if (line.startsWith('--- a/')) cur.fb = line.slice(6).trim(); }
    cur.lines.push(line);
  } push();
  const parsed = files.map(f => {
    let add = 0, del = 0, seen = false, rows = '';
    for (const l of f.lines) {
      if (l === '@@' || l.startsWith('@@ ')) { if (seen) rows += '<div class="diff-sep" aria-hidden="true"></div>'; seen = true; continue; }
      if (!seen && DIFF_PLUMBING_RE.test(l)) continue;
      const isA = l.startsWith('+') && (seen || !l.startsWith('+++')), isD = l.startsWith('-') && (seen || !l.startsWith('---'));
      if (isA) add++; else if (isD) del++; rows += `<div class="${isA ? 'diff-add' : (isD ? 'diff-del' : 'diff-ctx')}">${esc(l || ' ')}</div>`;
    }
    tAdd += add; tDel += del; return { path: f.path, add, del, rows };
  });
  const sumBar = `<summary class="diff-sum-bar">${DIFF_CHEV_SVG}<span class="diff-sum-l"><span class="diff-sum-title">Changes</span><span class="diff-sum-files">${parsed.length} ${parsed.length === 1 ? 'file' : 'files'}</span></span><span class="diff-stat${parsed.length === 1 ? ' is-single' : ''}">${tAdd ? `<b class="add">+${tAdd}</b>` : ''}${tDel ? `<b class="del">-${tDel}</b>` : ''}</span></summary>`;
  return `<details class="diff-wrap">${sumBar}<div class="diff-files">${parsed.map(f => `<div class="diff-file-card"><details class="diff-card" data-outcome-el="diff" data-outcome-label="${esc(f.path)}"><summary class="diff-file-head">${DIFF_CHEV_SVG}<span class="diff-f-ico-wrap">${iconFn ? iconFn(f.path) : diffLangSvg(f.path)}</span>${f.path !== 'Changes' ? `<button type="button" class="diff-path diff-path-btn" data-v5-open-file="${esc(f.path)}" data-v5-keep-overlay="1" onclick="event.preventDefault()" title="${esc(`Open ${f.path}`)}">${esc(f.path)}</button>` : '<span class="diff-path">Changes</span>'}<span class="diff-stat">${f.add ? `<b class="add">+${f.add}</b>` : ''}${f.del ? `<b class="del">-${f.del}</b>` : ''}</span><button type="button" class="el-comment-btn diff-comment-btn" data-comment-el="1" onclick="event.preventDefault();event.stopPropagation();commentOutcomeElement(this)" title="Quote diff" aria-label="Quote diff">Quote</button></summary><div class="diff-body">${f.rows}</div></details></div>`).join('')}</div></details>`;
}

const OUTCOME_IMG_EXT = /\.(?:png|jpe?g|webp|gif|svg)$/i;
const VIEWABLE_API_DOC_EXT = /\.(?:md|markdown|mdx|txt|log|json|sql|pdf|html?|csv|tsv|py|rs|ts|tsx|js|jsx|mjs|cjs|swift|svelte|toml|ya?ml|css|scss|sh|zsh|bash|go|java|kt|c|h|cpp|xml|graphql|ini|cfg|conf)$/i;
const BARE_ABS_FILE_RE = /^\/(?:var|Users|opt|home|tmp)\//;
function parseSafeHtmlImg(attrs) {
  const raw = String(attrs || '');
  const readAttr = name => {
    const m = raw.match(new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s"'=<>` + '`' + `]+))`, 'i'));
    return m ? (m[1] ?? m[2] ?? m[3] ?? '').replace(/&amp;/g, '&').trim() : '';
  };
  const src = readAttr('src');
  if (!src || !/^(?:https?:\/\/|\/(?:api\/files|app)\/|data:image\/)/i.test(src)) return null;
  return { src, alt: readAttr('alt') || readAttr('title') || '' };
}
export function lightboxNativeZoom({ naturalWidth, naturalHeight, viewportWidth, viewportHeight, maxRatio = 0.9 } = {}) {
  const vw = Math.max(1, Number(viewportWidth) || 1), vh = Math.max(1, Number(viewportHeight) || 1);
  const ratio = Number(maxRatio) > 0 && Number(maxRatio) <= 1 ? Number(maxRatio) : 0.9;
  const maxW = vw * ratio, maxH = vh * ratio;
  const nw = Number(naturalWidth) || 0, nh = Number(naturalHeight) || 0;
  if (nw <= 0 || nh <= 0) return { fitW: maxW, fitH: maxH, nativeZoom: 2, maxZoom: 6 };
  const scale = Math.min(1, maxW / nw, maxH / nh);
  const fitW = nw * scale, fitH = nh * scale;
  const nativeZoom = Math.max(2, Math.min(6, fitW > 0 ? (nw / fitW) : 1));
  const maxZoom = Math.max(6, nativeZoom * 2.5);
  return { fitW, fitH, nativeZoom, maxZoom };
}
export function clampLightboxPan({ zoom, panX, panY, fitW, fitH, viewportWidth, viewportHeight } = {}) {
  const z = Number(zoom) || 1;
  if (z <= 1.001) return { panX: 0, panY: 0 };
  const sw = Math.max(0, Number(fitW) || 0) * z, sh = Math.max(0, Number(fitH) || 0) * z;
  const vw = Math.max(0, Number(viewportWidth) || 0), vh = Math.max(0, Number(viewportHeight) || 0);
  const maxX = Math.max(0, (sw - vw) / 2), maxY = Math.max(0, (sh - vh) / 2);
  const clamp = (v, m) => Math.max(-m, Math.min(m, Number(v) || 0)) || 0;
  return { panX: clamp(panX, maxX), panY: clamp(panY, maxY) };
}
export function zoomLightboxAt({ zoom, panX, panY, nextZoom, cursorX, cursorY, centerX, centerY, fitW, fitH, viewportWidth, viewportHeight, maxZoom = 6 } = {}) {
  const prevZ = Math.max(1, Number(zoom) || 1);
  const lim = Math.max(1, Number(maxZoom) || 6);
  const z = Math.max(1, Math.min(lim, Number(nextZoom) || 1));
  if (z <= 1.001) return { zoom: 1, panX: 0, panY: 0 };
  const cx = Number(centerX) || 0, cy = Number(centerY) || 0;
  const ux = Number.isFinite(Number(cursorX)) ? Number(cursorX) : cx;
  const uy = Number.isFinite(Number(cursorY)) ? Number(cursorY) : cy;
  const px = Number(panX) || 0, py = Number(panY) || 0;
  const dx = (ux - cx - px) / prevZ, dy = (uy - cy - py) / prevZ;
  const clamped = clampLightboxPan({ zoom: z, panX: ux - cx - dx * z, panY: uy - cy - dy * z, fitW, fitH, viewportWidth, viewportHeight });
  return { zoom: z, panX: clamped.panX, panY: clamped.panY };
}
export function decodeHiveFileHref(rawHref) {
  const href = String(rawHref || '').replace(/&amp;/g, '&').trim();
  if (/^hive:\/\/file\?/i.test(href)) {
    const hashIdx = href.indexOf('#');
    const outerHash = hashIdx >= 0 ? href.slice(hashIdx) : '';
    const qs = (hashIdx >= 0 ? href.slice(0, hashIdx) : href).slice(href.indexOf('?') + 1);
    const m = qs.split('&').find(kv => kv.startsWith('path='));
    if (!m) return null;
    let d = m.slice(5); try { d = decodeURIComponent(d); } catch {}
    if (!d) return null;
    const innerHashIdx = d.indexOf('#');
    const innerHash = innerHashIdx >= 0 ? d.slice(innerHashIdx) : '';
    const cleanPath = innerHashIdx >= 0 ? d.slice(0, innerHashIdx) : d;
    if (!cleanPath) return null;
    const encPath = (cleanPath.startsWith('/') ? cleanPath : `/${cleanPath}`).split('/').map(encodeURIComponent).join('/');
    return { localPath: cleanPath, target: `hive://${encPath}${innerHash || outerHash}` };
  }
  if (href.startsWith('hive:///') || href.startsWith('file://')) {
    let raw = href.slice(7).replace(/^localhost(?=\/)/i, '');
    const hashIdx = raw.indexOf('#');
    const cleanRaw = hashIdx >= 0 ? raw.slice(0, hashIdx) : raw;
    let d = cleanRaw; try { d = decodeURIComponent(cleanRaw); } catch {}
    return { localPath: d, target: href };
  }
  if (BARE_ABS_FILE_RE.test(href)) {
    const hashIdx = href.indexOf('#');
    const cleanRaw = hashIdx >= 0 ? href.slice(0, hashIdx) : href;
    let d = cleanRaw; try { d = decodeURIComponent(cleanRaw); } catch {}
    return { localPath: d, target: href };
  }
  return null;
}
function resolveRelativeFileHref(baseDir, rawHref) {
  const dir = String(baseDir || '').trim().replace(/\/+$/, '');
  const href = String(rawHref || '').replace(/&amp;/g, '&').trim();
  if (!dir || !dir.startsWith('/') || dir.startsWith('/api/files')) return null;
  if (!href || /^(?:#|https?:|mailto:|tel:|javascript:|data:|blob:|hive:|file:|\/)/i.test(href)) return null;
  const hashIdx = href.indexOf('#');
  const hash = hashIdx >= 0 ? href.slice(hashIdx) : '';
  const noHash = (hashIdx >= 0 ? href.slice(0, hashIdx) : href).split('?')[0];
  if (!noHash) return null;
  let decoded = noHash; try { decoded = decodeURIComponent(noHash); } catch {}
  const segs = dir.split('/').concat(decoded.split('/')), out = [];
  for (const seg of segs) {
    if (!seg || seg === '.') continue;
    if (seg === '..') { if (out.length) out.pop(); continue; }
    out.push(seg);
  }
  const joined = `/${out.join('/')}`;
  return { localPath: joined, target: `${joined}${hash}` };
}
function isViewableApiFile(href, plainLabel = '') {
  const clean = String(href || '').replace(/&amp;/g, '&').trim();
  if (!/^\/api\/files\/[^\s]+$/i.test(clean)) return false;
  const noQ = clean.split(/[?#]/)[0];
  if (OUTCOME_IMG_EXT.test(noQ) || OUTCOME_IMG_EXT.test(plainLabel)) return false;
  return VIEWABLE_API_DOC_EXT.test(noQ) || VIEWABLE_API_DOC_EXT.test(plainLabel);
}
function isWebOutcomeImage(href, plainLabel, isBang = false) {
  const clean = String(href || '').replace(/&amp;/g, '&').trim();
  if (!clean || /^(?:hive|file):/i.test(clean)) return false;
  if (isBang) return /^(?:\/(?:api|app)\/|https?:\/\/|data:image\/)/i.test(clean);
  if (/^(?:https?:\/\/[^/]+)?\/api\/file-preview\?/i.test(clean)) {
    const qs = clean.slice(clean.indexOf('?') + 1).split('#')[0];
    const pm = qs.split('&').find(kv => kv.startsWith('path='));
    let p = pm ? pm.slice(5) : ''; try { p = decodeURIComponent(p); } catch {}
    return OUTCOME_IMG_EXT.test(p) || OUTCOME_IMG_EXT.test(plainLabel);
  }
  const noQ = clean.split(/[?#]/)[0];
  return /^(?:https?:\/\/[^/]+)?\/api\/files\//i.test(clean) ? (OUTCOME_IMG_EXT.test(noQ) || OUTCOME_IMG_EXT.test(plainLabel)) : (/^https?:\/\//i.test(clean) && OUTCOME_IMG_EXT.test(noQ));
}

const TEX_LOWER = { alpha:'α',beta:'β',gamma:'γ',delta:'δ',epsilon:'ϵ',varepsilon:'ε',zeta:'ζ',eta:'η',theta:'θ',vartheta:'ϑ',iota:'ι',kappa:'κ',varkappa:'ϰ',lambda:'λ',mu:'μ',nu:'ν',xi:'ξ',pi:'π',varpi:'ϖ',rho:'ρ',varrho:'ϱ',sigma:'σ',varsigma:'ς',tau:'τ',upsilon:'υ',phi:'ϕ',varphi:'φ',chi:'χ',psi:'ψ',omega:'ω' };
const TEX_UPPER = { Gamma:'Γ',Delta:'Δ',Theta:'Θ',Lambda:'Λ',Xi:'Ξ',Pi:'Π',Sigma:'Σ',Upsilon:'Υ',Phi:'Φ',Psi:'Ψ',Omega:'Ω' };
const TEX_SYM = {
  Box:'□',square:'□',blacksquare:'■',nabla:'∇',partial:'∂',hbar:'ℏ',ell:'ℓ',infty:'∞',aleph:'ℵ',Re:'ℜ',Im:'ℑ',wp:'℘',emptyset:'∅',varnothing:'∅',
  sim:'∼',simeq:'≃',approx:'≈',equiv:'≡',cong:'≅',propto:'∝',doteq:'≐',triangleq:'≜',neq:'≠',ne:'≠',le:'≤',leq:'≤',ge:'≥',geq:'≥',ll:'≪',gg:'≫',lesssim:'≲',gtrsim:'≳',
  pm:'±',mp:'∓',times:'×',div:'÷',cdot:'·',ast:'∗',star:'⋆',circ:'∘',bullet:'•',oplus:'⊕',otimes:'⊗',odot:'⊙',dagger:'†',ddagger:'‡',perp:'⊥',parallel:'∥',angle:'∠',
  to:'→',rightarrow:'→',leftarrow:'←',leftrightarrow:'↔',mapsto:'↦',Rightarrow:'⇒',implies:'⇒',Leftarrow:'⇐',Leftrightarrow:'⇔',iff:'⇔',uparrow:'↑',downarrow:'↓',updownarrow:'↕',
  in:'∈',notin:'∉',ni:'∋',subset:'⊂',subseteq:'⊆',supset:'⊃',supseteq:'⊇',cup:'∪',cap:'∩',setminus:'∖',forall:'∀',exists:'∃',neg:'¬',lnot:'¬',land:'∧',wedge:'∧',lor:'∨',vee:'∨',mid:'∣',nmid:'∤',
  sum:'∑',prod:'∏',coprod:'∐',int:'∫',iint:'∬',iiint:'∭',oint:'∮',dots:'…',ldots:'…',cdots:'⋯',vdots:'⋮',ddots:'⋱',
  langle:'⟨',rangle:'⟩',lceil:'⌈',rceil:'⌉',lfloor:'⌊',rfloor:'⌋',triangle:'△',therefore:'∴',because:'∵',prime:'′',degree:'°',backslash:'\\',
  '{':'{','}':'}','%':'%','_':'_','$':'$','&':'&','#':'#','|':'‖',
};
const TEX_FUNCS = new Set(['sin','cos','tan','cot','sec','csc','arcsin','arccos','arctan','sinh','cosh','tanh','exp','log','ln','lg','lim','limsup','liminf','sup','inf','max','min','arg','det','dim','gcd','hom','ker','Pr','deg','Tr','tr','rank','diag','sgn']);
const TEX_BIGOP = new Set(['∑','∏','∐','∫','∬','∭','∮']);
const TEX_ACCENTS = { dot:'˙',ddot:'¨',hat:'^',widehat:'^',bar:'¯',overline:'¯',tilde:'~',widetilde:'~',vec:'→' };
const TEX_SPACE = { ',':'0.17em',':':'0.22em','>':'0.22em',';':'0.28em',' ':'0.25em',quad:'1em',qquad:'2em','!':'-0.17em' };
const TEX_BB = { R:'ℝ',C:'ℂ',Z:'ℤ',N:'ℕ',Q:'ℚ',P:'ℙ',E:'𝔼',H:'ℍ',F:'𝔽',T:'𝕋',S:'𝕊',K:'𝕂',1:'𝟙' };
const TEX_CAL = { A:'𝒜',B:'ℬ',C:'𝒞',D:'𝒟',E:'ℰ',F:'ℱ',G:'𝒢',H:'ℋ',I:'ℐ',J:'𝒥',K:'𝒦',L:'ℒ',M:'ℳ',N:'𝒩',O:'𝒪',P:'𝒫',Q:'𝒬',R:'ℛ',S:'𝒮',T:'𝒯',U:'𝒰',V:'𝒱',W:'𝒲',X:'𝒳',Y:'𝒴',Z:'𝒵' };
const TEX_SKIP = new Set(['displaystyle','textstyle','scriptstyle','scriptscriptstyle','limits','nolimits','nonumber','notag','big','Big','bigg','Bigg','bigl','bigr','Bigl','Bigr','biggl','biggr','Biggl','Biggr']);
const TEX_ENV_DELIM = { cases:['{',''], pmatrix:['(',')'], bmatrix:['[',']'], Bmatrix:['{','}'], vmatrix:['|','|'], Vmatrix:['‖','‖'] };

export function renderLatexMathMl(tex, display = false, esc = s => String(s || '')) {
  const src = String(tex || '').trim();
  if (!src) return '';
  const parse = (s, depth = 0) => {
    if (depth > 10) return `<mtext>${esc(s)}</mtext>`;
    let i = 0;
    const n = s.length, skipWs = () => { while (i < n && /\s/.test(s[i])) i++; };
    const readCmd = () => {
      i++;
      if (i >= n) return '';
      if (!/[a-zA-Z]/.test(s[i])) return s[i++];
      let k = '';
      while (i < n && /[a-zA-Z]/.test(s[i])) k += s[i++];
      return k;
    };
    const readRawArg = () => {
      skipWs();
      if (i >= n) return '';
      if (s[i] !== '{') return s[i] === '\\' ? '\\' + readCmd() : s[i++];
      i++;
      let d = 1, out = '';
      while (i < n && d > 0) {
        const c = s[i++];
        if (c === '\\' && i < n) { out += c + s[i++]; continue; }
        if (c === '{') { d++; out += c; } else if (c === '}') { d--; if (d > 0) out += c; } else out += c;
      }
      return out;
    };
    const readAtom = () => {
      skipWs();
      if (i >= n) return '';
      const c = s[i];
      if (c === '{') return `<mrow>${parse(readRawArg(), depth + 1)}</mrow>`;
      if (c === '\\') {
        const cmd = readCmd();
        if (TEX_SKIP.has(cmd)) return '';
        if (cmd === 'left' || cmd === 'right') {
          skipWs();
          if (i < n && s[i] === '.') { i++; return ''; }
          if (i < n && s[i] === '\\') { const dc = readCmd(); return `<mo stretchy="true">${esc(TEX_SYM[dc] || dc)}</mo>`; }
          return i < n ? `<mo stretchy="true">${esc(s[i++])}</mo>` : '';
        }
        if (cmd in TEX_SPACE) return `<mspace width="${TEX_SPACE[cmd]}"/>`;
        if (cmd === 'text' || cmd === 'textrm' || cmd === 'mbox' || cmd === 'hbox') return `<mtext>${esc(readRawArg())}</mtext>`;
        if (cmd === 'operatorname') return `<mi mathvariant="normal">${esc(readRawArg())}</mi>`;
        if (cmd === 'mathrm' || cmd === 'mathsf' || cmd === 'mathtt' || cmd === 'mathbf' || cmd === 'boldsymbol' || cmd === 'bm' || cmd === 'mathit') {
          const mv = (cmd === 'mathbf' || cmd === 'boldsymbol' || cmd === 'bm') ? 'bold' : (cmd === 'mathsf' ? 'sans-serif' : (cmd === 'mathtt' ? 'monospace' : (cmd === 'mathit' ? 'italic' : 'normal')));
          const raw = readRawArg();
          return /^[a-zA-Z0-9\s._-]+$/.test(raw) ? `<mi mathvariant="${mv}">${esc(raw)}</mi>` : `<mrow mathvariant="${mv}">${parse(raw, depth + 1)}</mrow>`;
        }
        if (cmd === 'mathbb' || cmd === 'mathcal' || cmd === 'mathscr') {
          const mp = cmd === 'mathbb' ? TEX_BB : TEX_CAL, raw = readRawArg();
          return `<mi mathvariant="normal">${esc([...raw].map(ch => mp[ch] || ch).join(''))}</mi>`;
        }
        if (cmd === 'frac' || cmd === 'dfrac' || cmd === 'tfrac' || cmd === 'cfrac') {
          const a = readRawArg(), b = readRawArg();
          return `<mfrac><mrow>${parse(a, depth + 1)}</mrow><mrow>${parse(b, depth + 1)}</mrow></mfrac>`;
        }
        if (cmd === 'binom' || cmd === 'dbinom' || cmd === 'tbinom') {
          const a = readRawArg(), b = readRawArg();
          return `<mrow><mo stretchy="true">(</mo><mfrac linethickness="0"><mrow>${parse(a, depth + 1)}</mrow><mrow>${parse(b, depth + 1)}</mrow></mfrac><mo stretchy="true">)</mo></mrow>`;
        }
        if (cmd === 'sqrt') {
          skipWs();
          let idx = '';
          if (i < n && s[i] === '[') { i++; while (i < n && s[i] !== ']') idx += s[i++]; if (i < n) i++; }
          const body = parse(readRawArg(), depth + 1);
          return idx ? `<mroot><mrow>${body}</mrow><mrow>${parse(idx, depth + 1)}</mrow></mroot>` : `<msqrt><mrow>${body}</mrow></msqrt>`;
        }
        if (cmd === 'overset' || cmd === 'underset') {
          const a = parse(readRawArg(), depth + 1), b = parse(readRawArg(), depth + 1);
          return cmd === 'overset' ? `<mover><mrow>${b}</mrow><mrow>${a}</mrow></mover>` : `<munder><mrow>${b}</mrow><mrow>${a}</mrow></munder>`;
        }
        if (cmd === 'underline') return `<munder accentunder="true"><mrow>${parse(readRawArg(), depth + 1)}</mrow><mo stretchy="true">_</mo></munder>`;
        if (cmd in TEX_ACCENTS) {
          const body = parse(readRawArg(), depth + 1), str = (cmd === 'widehat' || cmd === 'overline' || cmd === 'widetilde') ? ' stretchy="true"' : '';
          return `<mover accent="true"><mrow>${body}</mrow><mo${str}>${esc(TEX_ACCENTS[cmd])}</mo></mover>`;
        }
        if (cmd === 'begin') {
          const env = readRawArg(), endTok = `\\end{${env}}`, idx = s.indexOf(endTok, i);
          const inner = idx >= 0 ? s.slice(i, idx) : s.slice(i);
          i = idx >= 0 ? idx + endTok.length : n;
          const rows = inner.split(/\\\\/).map(r => r.trim()).filter(Boolean)
            .map(r => `<mtr>${r.split('&').map(c => `<mtd>${parse(c, depth + 1)}</mtd>`).join('')}</mtr>`).join('');
          const tbl = `<mtable>${rows}</mtable>`, d = TEX_ENV_DELIM[env];
          return d ? `<mrow>${d[0] ? `<mo stretchy="true">${esc(d[0])}</mo>` : ''}${tbl}${d[1] ? `<mo stretchy="true">${esc(d[1])}</mo>` : ''}</mrow>` : tbl;
        }
        if (cmd in TEX_LOWER) return `<mi>${TEX_LOWER[cmd]}</mi>`;
        if (cmd in TEX_UPPER) return `<mi mathvariant="normal">${TEX_UPPER[cmd]}</mi>`;
        if (TEX_FUNCS.has(cmd)) return `<mi mathvariant="normal">${cmd}</mi>`;
        if (cmd in TEX_SYM) {
          const sym = TEX_SYM[cmd];
          return (cmd === 'Box' || cmd === 'square' || cmd === 'hbar' || cmd === 'ell' || cmd === 'infty' || cmd === 'aleph') ? `<mi mathvariant="normal">${esc(sym)}</mi>` : `<mo>${esc(sym)}</mo>`;
        }
        return `<mi mathvariant="normal">${esc(cmd)}</mi>`;
      }
      i++;
      if (c === '-') return '<mo>−</mo>';
      if (c === '\'') return '<mo>′</mo>';
      if (/[0-9]/.test(c)) { let num = c; while (i < n && (/[0-9]/.test(s[i]) || (s[i] === '.' && /[0-9]/.test(s[i + 1] || '')))) num += s[i++]; return `<mn>${num}</mn>`; }
      if (/[a-zA-Z]/.test(c)) return `<mi>${c}</mi>`;
      return `<mo>${esc(c)}</mo>`;
    };
    const items = [];
    while (i < n) {
      skipWs();
      if (i >= n) break;
      if (s[i] === '}') { i++; break; }
      let base = (s[i] === '^' || s[i] === '_') ? '<mrow></mrow>' : readAtom();
      let sub = '', sup = '';
      for (;;) {
        const sv = i; skipWs();
        if (i < n && s[i] === '\'') {
          let pr = ''; while (i < n && s[i] === '\'') { pr += '′'; i++; }
          sup = sup ? `<mrow>${sup}<mo>${pr}</mo></mrow>` : `<mo>${pr}</mo>`;
          continue;
        }
        if (i < n && (s[i] === '^' || s[i] === '_')) {
          const isSup = s[i++] === '^', val = readAtom() || '<mrow></mrow>';
          if (isSup) sup = val; else sub = val;
          continue;
        }
        i = sv; break;
      }
      if (sub || sup) {
        const isBig = display && [...TEX_BIGOP].some(op => base.includes(`>${op}<`));
        if (sub && sup) base = isBig ? `<munderover>${base}${sub}${sup}</munderover>` : `<msubsup>${base}${sub}${sup}</msubsup>`;
        else if (sup) base = isBig ? `<mover>${base}${sup}</mover>` : `<msup>${base}${sup}</msup>`;
        else base = isBig ? `<munder>${base}${sub}</munder>` : `<msub>${base}${sub}</msub>`;
      }
      if (base) items.push(base);
    }
    return items.length === 1 ? items[0] : items.join('');
  };
  return `<math xmlns="http://www.w3.org/1998/Math/MathML" display="${display ? 'block' : 'inline'}"><mrow>${parse(src, 0)}</mrow></math>`;
}

function maskInlineMath(text, tokens, esc) {
  let out = '', i = 0;
  const n = text.length;
  const push = (tex, disp) => { const idx = tokens.length; tokens.push(renderLatexMathMl(tex, disp, esc)); return `\uE002MATH${idx}\uE003`; };
  while (i < n) {
    const c = text[i];
    if (c === '\\') {
      if (text[i + 1] === '(' || text[i + 1] === '[') {
        const isDisp = text[i + 1] === '[', close = isDisp ? '\\]' : '\\)';
        const end = text.indexOf(close, i + 2);
        if (end > i + 2 && text.slice(i + 2, end).trim()) { out += push(text.slice(i + 2, end), isDisp); i = end + 2; continue; }
      }
      out += c + (text[i + 1] || ''); i += 2; continue;
    }
    if (c === '$') {
      if (text[i + 1] === '$') {
        const end = text.indexOf('$$', i + 2);
        if (end > i + 2 && text.slice(i + 2, end).trim()) { out += push(text.slice(i + 2, end), true); i = end + 2; continue; }
        out += '$$'; i += 2; continue;
      }
      if (i + 1 < n && !/\s/.test(text[i + 1])) {
        let j = i + 1, found = -1;
        while (j < n) {
          if (text[j] === '\\') { j += 2; continue; }
          if (text[j] === '\n') break;
          if (text[j] === '$') {
            if (!/\s/.test(text[j - 1]) && !/[0-9$]/.test(text[j + 1] || '')) found = j;
            break;
          }
          j++;
        }
        if (found > i + 1) { out += push(text.slice(i + 1, found), false); i = found + 1; continue; }
      }
    }
    out += c; i++;
  }
  return out;
}

const AUTO_FILE_EXT = 'md|markdown|mdx|txt|pdf|html|htm|sh|bash|zsh|rs|swift|py|js|mjs|cjs|ts|tsx|jsx|svelte|json|toml|yaml|yml|css|scss|sql|lean|c|h|cpp|go|java|kt|csv|tsv|xml|png|jpg|jpeg|webp|svg|tex';
const CODE_FILE_RE = new RegExp(`^(?:~\\/|\\.\\.?\\/|\\/)?(?:(?:[A-Z][A-Za-z0-9_-]*\\s+\\d+|[A-Za-z0-9_.-]+)\\/)*[A-Za-z0-9_.-]+\\.(?:${AUTO_FILE_EXT})(?::\\d+(?:-\\d+)?)?$`, 'i');
const PROSE_FILE_RE = new RegExp(`https?:\\/\\/[^\\s<>"')]+|[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\\.[A-Za-z]{2,}|(?<![A-Za-z0-9_@/.:-])((?:~\\/|\\.\\.?\\/|\\/)?(?:(?:[A-Z][A-Za-z0-9_-]*\\s+\\d+|[A-Za-z0-9_.-]+)\\/)*[A-Za-z0-9_.-]+\\.(?:${AUTO_FILE_EXT})(?::\\d+(?:-\\d+)?)?)(?![A-Za-z0-9_/-]|\\.[A-Za-z0-9])`, 'gi');
const CODE_HIVE_ROUTE_RE = /^(?:(?:hive:\/\/app\/|\/app\/)([a-z0-9][a-z0-9._-]{0,95})|\/api\/tasks\/(\d+)\/view)$/i;
const PROSE_HIVE_ROUTE_RE = /(?<![A-Za-z0-9_@:/-])(?:(?:hive:\/\/app\/|\/app\/)([a-z0-9][a-z0-9._-]{0,95})|\/api\/tasks\/(\d+)\/view)(?![A-Za-z0-9_/-])/gi;

export function renderRichOutcomeHtml(raw, esc, { baseDir = '', project = '' } = {}) {
  const jsAttr = s => String(s || '').replace(/\\/g, '\\\\').replace(/'/g, '&#39;');
  const fileJumpLink = (rawPath, innerHtml) => {
    const lm = String(rawPath || '').match(/^(.*):(\d+(?:-\d+)?)$/);
    const cleanP = (lm ? lm[1] : String(rawPath || '')).replace(/^\.\//, '');
    const anchor = lm ? `#L${lm[2].replace('-', '-L')}` : '';
    const href = `hive://file?path=${encodeURIComponent(cleanP)}${project ? `&project=${encodeURIComponent(project)}` : ''}${anchor}`;
    const t = esc(href);
    return `<a href="${t}" class="hive-jump hive-file-link" title="${esc(rawPath)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')">${innerHtml}</a>`;
  };
  const shotBtn = (srcEsc, capEsc, compact = false) => {
    const alt = capEsc || 'Evidence screenshot';
    const st = compact ? ' style="margin:0;max-width:240px;text-align:left;color:var(--fg)"' : '';
    const imgSt = compact ? ' style="width:auto;height:auto;max-width:100%;max-height:165px;object-fit:contain"' : '';
    return `<span class="ev-shot-wrap" data-outcome-el="image" data-outcome-src="${srcEsc}" data-outcome-label="${alt}"><button type="button" class="ev-shot"${st} onclick="openLightbox('${jsAttr(srcEsc)}','${jsAttr(alt)}')"><img src="${srcEsc}" alt="${alt}" loading="lazy"${imgSt}>${capEsc ? `<span>${capEsc}</span>` : ''}</button><button type="button" class="el-comment-btn" data-comment-el="1" onclick="event.preventDefault();event.stopPropagation();commentOutcomeElement(this)" title="Quote image" aria-label="Quote image">Quote</button></span>`;
  };
  let gallery = [], gallerySeen = new Set();
  const inline = s => {
    const htmlImgs = [], codeSpans = [], mathSpans = [], linkSpans = [];
    const stashLink = html => { const idx = linkSpans.length; linkSpans.push(html); return `\uE002LNK${idx}\uE003`; };
    const expandCodePlain = str => str.replace(/\uE002CODE(\d+)\uE003/g, (_, idx) => `<code>${esc(codeSpans[Number(idx)])}</code>`);
    let masked = String(s || '').replace(/`([^`]+)`/g, (_, c) => {
      const idx = codeSpans.length; codeSpans.push(c); return `\uE002CODE${idx}\uE003`;
    });
    masked = masked.replace(/<img\b([^>]*?)\/?>/gi, (m, attrs) => {
      const parsed = parseSafeHtmlImg(attrs);
      if (!parsed) return m;
      const idx = htmlImgs.length;
      htmlImgs.push(parsed);
      return `\uE002HIMG${idx}\uE003`;
    });
    if (masked.includes('$') || masked.includes('\\(') || masked.includes('\\[')) {
      masked = maskInlineMath(masked, mathSpans, esc);
    }
    let out = esc(masked);
    out = out.replace(/\*\*((?:(?!\*\*).)+)\*\*/g, '<strong>$1</strong>').replace(/(?<![\w*])\*(?!\s|\*)([^*]+?)(?<!\s|\*)\*(?![\w*])/g, '<em>$1</em>');
    out = out.replace(/(!?)\[([^\]]+)\]\(((?:hive:\/\/|file:\/\/|\/(?:var|Users|opt|home|tmp)\/)(?:[^()\s]|\([^()\s]*\))+)\)/g, (_, bang, rawLbl, href) => {
      const lbl = expandCodePlain(rawLbl), f = decodeHiveFileHref(href);
      const plain = lbl.replace(/<[^>]+>/g, '').trim();
      if (f && (OUTCOME_IMG_EXT.test(f.localPath) || (bang && OUTCOME_IMG_EXT.test(plain)))) {
        const rawSrc = esc(`/api/file-preview?path=${encodeURIComponent(f.localPath)}&raw=1`);
        const cap = plain || esc(f.localPath.split(/[\\/]/).pop() || 'Image');
        if (!gallerySeen.has(rawSrc)) { gallerySeen.add(rawSrc); gallery.push({ srcEsc: rawSrc, capEsc: cap }); }
      }
      const t = f ? esc(f.target) : href, title = f ? ` title="${esc(f.localPath)}"` : '';
      return stashLink(`<a href="${t}" class="hive-jump"${title} onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')">${lbl} ›</a>`);
    });
    out = out.replace(/(!?)\[([^\]]+)\]\(((?:https?:\/\/|\/(?:api|app)\/)(?:[^()\s]|\([^()\s]*\))+)\)/g, (_, bang, rawLbl, href) => {
      const lbl = expandCodePlain(rawLbl), plain = lbl.replace(/<[^>]+>/g, '').trim();
      if (isWebOutcomeImage(href, plain, !!bang)) {
        if (!gallerySeen.has(href)) { gallerySeen.add(href); gallery.push({ srcEsc: href, capEsc: plain }); }
        return stashLink(`<a href="${href}" target="_blank" rel="noopener" onclick="event.preventDefault();openLightbox('${jsAttr(href)}','${jsAttr(plain || 'Image')}')">${lbl}</a>`);
      }
      if (!bang && isViewableApiFile(href, plain)) {
        return stashLink(`<a href="${href}" class="hive-jump" onclick="event.preventDefault();openHiveTarget('${jsAttr(href)}')">${lbl} ›</a>`);
      }
      return stashLink(`<a href="${href}" target="_blank" rel="noopener">${lbl}</a>`);
    });
    if (baseDir) {
      out = out.replace(/(!?)\[([^\]]+)\]\(((?:[^()\s]|\([^()\s]*\))+)\)/g, (m, bang, rawLbl, href) => {
        const rel = resolveRelativeFileHref(baseDir, href);
        if (!rel) return m;
        const lbl = expandCodePlain(rawLbl), plain = lbl.replace(/<[^>]+>/g, '').trim();
        if (bang && OUTCOME_IMG_EXT.test(rel.localPath)) {
          const rawSrc = esc(`/api/file-preview?path=${encodeURIComponent(rel.localPath)}&raw=1`);
          if (!gallerySeen.has(rawSrc)) { gallerySeen.add(rawSrc); gallery.push({ srcEsc: rawSrc, capEsc: plain }); }
          return stashLink(`<a href="${rawSrc}" onclick="event.preventDefault();openLightbox('${jsAttr(rawSrc)}','${jsAttr(plain || 'Image')}')">${lbl}</a>`);
        }
        const t = esc(rel.target);
        return stashLink(`<a href="${t}" class="hive-jump" title="${esc(rel.localPath)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')">${lbl} ›</a>`);
      });
    }
    if (codeSpans.length) {
      out = out.replace(/\uE002CODE(\d+)\uE003/g, (_, idx) => {
        const rawCode = codeSpans[Number(idx)], trim = rawCode.trim();
        const rm = trim.match(CODE_HIVE_ROUTE_RE);
        if (rm) {
          const href = rm[1] ? `hive://app/${rm[1].replace(/\.+$/, '')}` : `hive://task-view/${rm[2]}`;
          const t = esc(href);
          return stashLink(`<a href="${t}" class="hive-jump hive-file-link" title="${esc(trim)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')"><code>${esc(rawCode)}</code></a>`);
        }
        if (CODE_FILE_RE.test(trim) && !/:\/\//.test(trim) && !trim.includes('@')) return stashLink(fileJumpLink(trim, `<code>${esc(rawCode)}</code>`));
        return stashLink(`<code>${esc(rawCode)}</code>`);
      });
    }
    out = out.split(/(<[^>]+>|\uE002[A-Z]+\d+\uE003)/g).map(seg => (!seg || seg.startsWith('<') || seg.startsWith('\uE002')) ? seg : seg.replace(PROSE_FILE_RE, (m, fp) => fp ? fileJumpLink(fp, esc(fp)) : m).replace(PROSE_HIVE_ROUTE_RE, (m, slug, tid) => { const h = slug ? `hive://app/${slug.replace(/\.+$/, '')}` : `hive://task-view/${tid}`; const t = esc(h); return `<a href="${t}" class="hive-jump hive-file-link" title="${esc(m)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(t)}')">${esc(m)}</a>`; })).join('');
    if (linkSpans.length) out = out.replace(/\uE002LNK(\d+)\uE003/g, (_, idx) => linkSpans[Number(idx)] || '');
    if (htmlImgs.length) {
      out = out.replace(/\uE002HIMG(\d+)\uE003/g, (_, idx) => {
        const im = htmlImgs[Number(idx)];
        return im ? shotBtn(esc(im.src), esc(im.alt), true) : '';
      });
    }
    if (mathSpans.length) out = out.replace(/\uE002MATH(\d+)\uE003/g, (_, idx) => mathSpans[Number(idx)] || '');
    return out;
  };
  const lines = String(raw || '').replace(/\s*\[(?:R|M)\d+\]/g, '').replace(/\r\n/g, '\n').split('\n');
  const out = [];
  let inCode = false, codeLang = '', codeBuf = [], listTag = '', tbl = [];
  const flushGallery = () => {
    if (!gallery.length) return;
    out.push(`<div class="ev-gallery" style="display:flex;flex-wrap:wrap;gap:10px;margin:8px 0 14px;align-items:flex-start">${gallery.map(g => shotBtn(g.srcEsc, g.capEsc, gallery.length > 1)).join('')}</div>`);
    gallery = []; gallerySeen = new Set();
  };
  const flushList = () => { if (listTag) { out.push(`</${listTag}>`); listTag = ''; flushGallery(); } };
  const flushTable = () => {
    if (!tbl.length) return;
    const rows = tbl.filter(r => !/^\|?\s*[-:| ]+\|?\s*$/.test(r));
    if (rows.length) {
      const cells = r => r.replace(/^\||\|$/g, '').split('|').map(c => c.trim());
      const head = cells(rows[0]);
      out.push(`<table><thead><tr>${head.map(c => `<th>${inline(c)}</th>`).join('')}</tr></thead><tbody>${rows.slice(1).map(r => `<tr>${cells(r).map(c => `<td>${inline(c)}</td>`).join('')}</tr>`).join('')}</tbody></table>`);
    }
    tbl = []; flushGallery();
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i], t = line.trim();
    if (t.startsWith('```')) { flushList(); flushTable(); flushGallery();
      if (inCode) {
        const body = codeBuf.join('\n');
        const isDiff = codeLang === 'diff' || (body.includes('\n@@ ') && (body.includes('+++ ') || body.includes('diff --git ')));
        out.push(isDiff ? renderDiffOutcomeHtml(body, esc) : `<pre><code>${esc(body)}</code></pre>`);
        codeBuf = []; codeLang = ''; inCode = false;
      } else { codeLang = t.slice(3).trim().toLowerCase(); inCode = true; }
      continue;
    }
    if (inCode) { codeBuf.push(line); continue; }
    if (t.startsWith('$$') || t.startsWith('\\[')) {
      const closeTok = t.startsWith('\\[') ? '\\]' : '$$';
      let rest = t.slice(2), closed = false, j = i + 1;
      const endPos = rest.indexOf(closeTok);
      const mBuf = [];
      if (endPos >= 0) { mBuf.push(rest.slice(0, endPos)); closed = true; }
      else {
        mBuf.push(rest);
        while (j < lines.length) {
          const lt = lines[j].trim(), ep = lt.indexOf(closeTok);
          if (ep >= 0) { mBuf.push(lt.slice(0, ep)); closed = true; j++; break; }
          mBuf.push(lines[j]); j++;
        }
      }
      const expr = mBuf.join('\n').trim();
      if (closed && expr) {
        flushList(); flushTable(); flushGallery();
        out.push(`<div class="md-math-block">${renderLatexMathMl(expr, true, esc)}</div>`);
        i = j - 1; continue;
      }
    }
    if (/^<details\b[^>]*>/i.test(t)) { flushList(); flushTable(); flushGallery();
      const inner = [t.replace(/^<details\b[^>]*>/i, '')];
      let depth = 1;
      if (/<\/details>/i.test(inner[0])) { inner[0] = inner[0].replace(/<\/details>[\s\S]*$/i, ''); depth = 0; }
      while (depth > 0 && ++i < lines.length) {
        const cur = lines[i];
        if (/<details\b/i.test(cur)) depth++;
        if (/<\/details>/i.test(cur)) {
          depth--;
          if (depth === 0) { const before = cur.replace(/<\/details>[\s\S]*$/i, ''); if (before.trim()) inner.push(before); break; }
        }
        inner.push(cur);
      }
      let body = inner.join('\n').trim(), sum = 'Details';
      const sm = body.match(/<summary\b[^>]*>([\s\S]*?)<\/summary>/i);
      if (sm) { const s = sm[1].replace(/<[^>]+>/g, '').trim(); if (s) sum = s; body = body.replace(sm[0], '').trim(); }
      if (body) out.push(`<details class="outcome-details"><summary>${inline(sum)}</summary><div class="outcome-details-body">${renderRichOutcomeHtml(body, esc, { baseDir, project })}</div></details>`);
      flushGallery(); continue;
    }
    if (t.startsWith('|') && t.endsWith('|') && t.includes('|')) { flushList(); tbl.push(t); continue; }
    flushTable();
    const imgM = t.match(/^(?:[-*•]\s+|\d+\.\s+)?!\[([^\]]*)\]\((?:<([^>\n]+)>|([^)\s]+))\)$/);
    if (imgM) {
      flushList(); flushGallery();
      const cap = imgM[1], src = imgM[2] || imgM[3], f = decodeHiveFileHref(src), rel = !f && baseDir ? resolveRelativeFileHref(baseDir, src) : null;
      if (f && OUTCOME_IMG_EXT.test(f.localPath)) {
        out.push(shotBtn(esc(`/api/file-preview?path=${encodeURIComponent(f.localPath)}&raw=1`), esc(cap || f.localPath.split(/[\\/]/).pop() || 'Image')));
      } else if (f) {
        out.push(`<a href="${esc(f.target)}" class="hive-jump" title="${esc(f.localPath)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(esc(f.target))}')">${esc(cap || f.localPath.split(/[\\/]/).pop() || 'Image')} ›</a>`);
      } else if (rel && OUTCOME_IMG_EXT.test(rel.localPath)) {
        out.push(shotBtn(esc(`/api/file-preview?path=${encodeURIComponent(rel.localPath)}&raw=1`), esc(cap)));
      } else if (rel) {
        out.push(`<a href="${esc(rel.target)}" class="hive-jump" title="${esc(rel.localPath)}" onclick="event.preventDefault();openHiveTarget('${jsAttr(esc(rel.target))}')">${esc(cap || rel.localPath.split(/[\\/]/).pop() || 'File')} ›</a>`);
      } else {
        out.push(shotBtn(esc(src), esc(cap)));
      }
      continue;
    }
    const rawImgM = t.match(/^(?:[-*•]\s+|\d+\.\s+)?<img\b([^>]*?)\/?>$/i);
    if (rawImgM) {
      const parsed = parseSafeHtmlImg(rawImgM[1]);
      if (parsed) { flushList(); flushGallery(); out.push(shotBtn(esc(parsed.src), esc(parsed.alt))); continue; }
    }
    const hM = t.match(/^(#{1,3})\s+(.+)$/);
    if (hM) { flushList(); const lvl = hM[1].length; out.push(`<h${lvl}>${inline(hM[2])}</h${lvl}>`); flushGallery(); continue; }
    const ulM = t.match(/^[-*•]\s+(.+)$/);
    if (ulM) { if (listTag !== 'ul') { flushList(); listTag = 'ul'; out.push('<ul>'); } out.push(`<li>${inline(ulM[1])}</li>`); continue; }
    const olM = t.match(/^\d+\.\s+(.+)$/);
    if (olM) { if (listTag !== 'ol') { flushList(); listTag = 'ol'; out.push('<ol>'); } out.push(`<li>${inline(olM[1])}</li>`); continue; }
    flushList();
    if (!t) continue;
    if (/^---+$/.test(t)) { out.push('<hr style="border:0;border-top:1px solid var(--line);margin:14px 0">'); continue; }
    out.push(`<p>${inline(t)}</p>`); flushGallery();
  }
  if (inCode && codeBuf.length) out.push(`<pre><code>${esc(codeBuf.join('\n'))}</code></pre>`);
  flushList(); flushTable(); flushGallery();
  return `<div class="md-rich">${out.join('')}</div>`;
}

export function stepInfo(r) {
  const tail = p => { const a = String(p || '').split(/[\\/]/).filter(Boolean); return a.length >= 2 ? `${a.at(-2)}/${a.at(-1)}` : a.at(-1) || ''; };
  const lineCount = s => (typeof s === 'string' && s.length ? s.split('\n').length : 0);
  const diffCounts = args => {
    if (!args || typeof args !== 'object') return [0, 0];
    if (Number(args.added) > 0 || Number(args.removed) > 0) return [Number(args.added) || 0, Number(args.removed) || 0];
    const edits = Array.isArray(args.Edits) ? args.Edits : (Array.isArray(args.edits) ? args.edits : null);
    if (edits) return edits.reduce(([a, rm], e) => [a + Math.max(lineCount(e?.Replacement), lineCount(e?.new_string)), rm + Math.max(lineCount(e?.Target), lineCount(e?.old_string))], [0, 0]);
    const rm = Math.max(lineCount(args.Target), lineCount(args.old_string), lineCount(args.TargetContent));
    const ad = Math.max(lineCount(args.Replacement), lineCount(args.new_string), lineCount(args.ReplacementContent), lineCount(args.Content), lineCount(args.content));
    return [ad, rm];
  };
  const cleanArgs = (args, omit = []) => Object.keys(args || {}).sort().map(k => {
    if (omit.includes(k) || k.startsWith('_')) return '';
    const v = args[k];
    const s = typeof v === 'string' ? v.trim() : JSON.stringify(v);
    return s && s !== '{}' && s !== '[]' ? `${k}: ${s.slice(0, 4000)}` : '';
  }).filter(Boolean).join('\n');
  if (r.who === 'subagent') try {
    const v = JSON.parse(r.text), nm = v.name || 'Subagent', st = v.status || '';
    const input = String(v.prompt || '').trim(), output = String(v.summary || '').trim();
    return { key: v.id || null, kind: 'subagent', label: `Subagent: ${nm}`, badge: st, added: 0, removed: 0, input, output, detail: [input, output].filter(Boolean).join('\n\n') };
  } catch {}
  if (r.who === 'files') {
    try {
      const v = JSON.parse(r.text);
      if (Array.isArray(v.changes) && v.changes.length) {
        const verb = k => ({ add: 'Created', create: 'Created', delete: 'Deleted', remove: 'Deleted', move: 'Moved' }[String(k || '').toLowerCase()] || 'Edited');
        const add = v.changes.reduce((n, c) => n + (Number(c.added) || 0), 0);
        const rem = v.changes.reduce((n, c) => n + (Number(c.removed) || 0), 0);
        const paths = v.changes.map(c => c.path).filter(Boolean).join('\n');
        return { key: v.id || null, kind: 'edit', label: v.changes.slice(0, 4).map(c => `${verb(c.kind)} ${tail(c.path)}`).join(', ') + (v.changes.length > 4 ? ` (+${v.changes.length - 4} more)` : ''), badge: '', added: add, removed: rem, input: paths, output: '', detail: paths };
      }
      const p = v.path || v.file_path || v.Path;
      if (p) {
        const [add, rem] = diffCounts(v);
        const verb = ['add', 'create'].includes(String(v.kind || '').toLowerCase()) ? 'Created' : 'Edited';
        const out = String(v.output || '').trim().slice(0, 12000);
        return { key: null, kind: 'edit', label: `${verb} ${tail(p)}`, badge: '', added: add, removed: rem, input: p, output: out, detail: [p, out].filter(Boolean).join('\n') };
      }
    } catch {}
    const line = String(r.text || '').trim().split('\n')[0];
    return { key: null, kind: 'edit', label: /^[\/~]/.test(line) ? `Edited ${tail(line)}` : line.slice(0, 140), badge: '', added: 0, removed: 0, input: /^[\/~]/.test(line) ? line : '', output: '', detail: /^[\/~]/.test(line) ? line : '' };
  }
  if (r.who === 'command') {
    const [first = '', ...rest] = String(r.text || '').split('\n');
    const output = rest.join('\n').trim().slice(0, 12000);
    return { key: null, kind: 'cmd', label: first.trim().slice(0, 180), badge: '', added: 0, removed: 0, input: first.trim(), output, detail: output };
  }
  if (r.who === 'tool-item' || (r.who === 'tool' && String(r.text || '').trim().startsWith('{'))) try {
    const v = JSON.parse(r.text), name = String(v.tool || v.command || v.type || 'step'), low = name.toLowerCase();
    const args = (v.arguments && typeof v.arguments === 'object') ? v.arguments : ((v.args && typeof v.args === 'object') ? v.args : {});
    const badge = v.status === 'failed' ? 'failed' : (v.status === 'inProgress' && !r._staleRunning) ? 'running' : '';
    const output = String(v.output || '').trim().slice(0, 12000);
    const pick = (...ks) => ks.map(k => String(args[k] ?? '').trim()).find(Boolean) || '';
    if (['edit_file', 'write_file', 'write_to_file', 'replace_file_content', 'multi_replace_file_content', 'edit', 'write'].includes(low)) {
      const p = pick('Path', 'path', 'file_path', 'TargetFile'), [added, removed] = diffCounts(args);
      const verb = low.startsWith('write') ? 'Wrote' : 'Edited';
      return { key: v.id, kind: 'edit', label: p ? `${verb} ${tail(p)}` : `${verb} file`, badge, added, removed, input: p || cleanArgs(args), output, detail: [p, output].filter(Boolean).join('\n') };
    }
    if (['read_file', 'view_file', 'read', 'grep_search', 'grep', 'find_by_name', 'glob', 'list_dir', 'search_web'].includes(low)) {
      const target = pick('Path', 'path', 'file_path', 'target', 'query', 'Query', 'Pattern', 'pattern', 'SearchPath', 'DirectoryPath');
      const sl = args.StartLine ?? args.start_line, el = args.EndLine ?? args.end_line;
      const rng = sl && el ? ` (L${sl}–${el})` : '';
      const label = low === 'search_web' ? `Web search: ${target.slice(0, 90)}` : low.includes('grep') ? `Searched ${target.slice(0, 90)}` : (target ? `Read ${tail(target)}${rng}` : 'Read file');
      return { key: v.id, kind: 'read', label, badge, added: 0, removed: 0, input: target || cleanArgs(args), output, detail: [target, output].filter(Boolean).join('\n') };
    }
    if (['manage_worker', 'handoff', 'send_message', 'delegate', 'message_task', 'sessions'].includes(low)) {
      const act = pick('action').toLowerCase(), tid = Number(args.task || 0), recip = pick('Recipient', 'recipient', 'title');
      const sent = pick('message', 'Message', 'text', 'prompt', 'request', 'Prompt');
      const targetLbl = tid > 0 ? `worker #${tid}` : (recip ? recip.slice(0, 40) : 'agent');
      const verb = act === 'check_in' ? 'Checked in on' : (low.includes('hand') ? 'Handed off to' : (act === 'list' ? 'Listed' : 'Messaged'));
      const label = act === 'list' ? 'Listed live sessions' : `${verb} ${targetLbl}`;
      const input = (sent || cleanArgs(args)).slice(0, 700);
      return { key: v.id, kind: 'agent', label, badge, added: 0, removed: 0, input, output, detail: [input, output].filter(Boolean).join('\n\n') };
    }
    if (['spawn_subagent', 'invoke_subagent'].includes(low)) {
      const ttl = pick('title', 'Role', 'role', 'TypeName'), prompt = pick('prompt', 'Prompt').slice(0, 700);
      return { key: v.id, kind: 'subagent', label: ttl ? `Launched subagent: ${ttl.slice(0, 64)}` : 'Launched subagent', badge, added: 0, removed: 0, input: prompt, output, detail: [prompt, output].filter(Boolean).join('\n\n') };
    }
    if (['add_tasks', 'end_tasks', 'schedule_task'].includes(low)) {
      const batch = Array.isArray(args.tasks) ? args.tasks : [], titles = batch.map(x => x?.title).filter(Boolean);
      const single = pick('title', 'outcome');
      const label = low === 'add_tasks' ? (titles.length ? `Created ${titles.length} task${titles.length === 1 ? '' : 's'}` : (single ? `Created task: ${single.slice(0, 64)}` : 'Created task'))
        : low === 'end_tasks' ? (batch.length > 1 ? `Completed ${batch.length} tasks` : (args.done === false ? 'Paused task for input' : 'Completed task'))
        : (single ? `Scheduled: ${single.slice(0, 64)}` : 'Scheduled task');
      const input = (titles.length ? titles.map(t => `• ${t}`).join('\n') : (single || cleanArgs(args))).slice(0, 700);
      return { key: v.id, kind: 'task', label, badge, added: 0, removed: 0, input, output, detail: [input, output].filter(Boolean).join('\n\n') };
    }
    if (['run_command', 'mac_shell', 'vm_shell', 'windows_shell', 'bash'].includes(low)) {
      const cmd = pick('command', 'CommandLine', 'toolSummary');
      return { key: v.id, kind: 'cmd', label: cmd ? `$ ${cmd.split('\n')[0].slice(0, 110)}` : name, badge, added: 0, removed: 0, input: cmd.slice(0, 400), output, detail: output };
    }
    if (low.startsWith('browser_')) {
      const u = pick('url', 'text'), verb = name.replace(/^browser_/, '').replace(/_/g, ' ');
      const input = cleanArgs(args).slice(0, 500);
      return { key: v.id, kind: 'browser', label: u ? `Browser ${verb}: ${u.slice(0, 64)}` : `Browser: ${verb}`, badge, added: 0, removed: 0, input, output, detail: [input, output].filter(Boolean).join('\n\n') };
    }
    const input = cleanArgs(args, ['html']).slice(0, 500);
    const what = pick('text', 'title', 'summary', 'query', 'key', 'action');
    const label = what ? `${name.replace(/_/g, ' ')}: ${what.slice(0, 72)}` : name;
    return { key: v.id, kind: 'tool', label: label.slice(0, 120), badge, added: 0, removed: 0, input, output, detail: [input, output].filter(Boolean).join('\n\n') };
  } catch {}
  return { key: null, kind: 'tool', label: String(r.text || '').trim().split('\n')[0].slice(0, 140), badge: '', added: 0, removed: 0, input: '', output: '', detail: '' };
}

export function quoteMiddleEllipsis(raw, maxChars = 34) {
  const one = String(raw || '').replace(/\s+/g, ' ').trim();
  if (one.length <= maxChars || maxChars < 10) return one;
  const h = Math.max(4, Math.floor((maxChars - 3) / 2) + 1), t = Math.max(4, maxChars - 3 - h);
  return `${one.slice(0, h).trimEnd()} … ${one.slice(-t).trimStart()}`;
}
export function extractOwnerQuote(part) {
  const lines = String(part || '').split('\n');
  return (lines.length && lines.every(l => l === '>' || l.startsWith('> '))) ? lines.map(l => l.startsWith('> ') ? l.slice(2) : '').join('\n').trim() : null;
}

const TRIG_MAP = { pre_tool: 'before edit', pretooluse: 'before edit', before_edit: 'before edit', on_prompt: 'on prompt', userpromptsubmit: 'on prompt', prompt: 'on prompt', before_commit: 'before commit', pre_commit: 'before commit', after_compact: 'after compact', precompact: 'after compact', session_start: 'session start', sessionstart: 'session start' };
const parseObj = v => { if (v && typeof v === 'object' && !Array.isArray(v)) return v; try { const s = String(v || '').trim(); const p = s ? JSON.parse(s) : null; return p && typeof p === 'object' && !Array.isArray(p) ? p : null; } catch { return null; } };
const fmtTokens = n => n <= 0 ? '' : n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(/\.0$/, '')}M tok` : n >= 1e3 ? `${(n / 1e3).toFixed(1).replace(/\.0$/, '')}k tok` : `${n} tok`;
export function taskProof(t, agents) {
  const plural = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
  const trigLabel = s => { const k = String(s || '').trim().toLowerCase(); return TRIG_MAP[k] || k.replace(/_/g, ' '); };
  const parts = [], help = [], tools = Number(t.tool_calls || 0), errs = Number(t.tool_errors || 0);
  const passed = Number(t.checks_passed || 0), failed = Number(t.checks_failed || 0), diff = String(t.diff_stat || '').trim();
  if (tools > 0) { const s = plural(tools, 'tool') + (errs > 0 ? ` (${plural(errs, 'error')})` : ''); parts.push(s); help.push(s); }
  if (passed > 0 && failed > 0) { parts.push(`${plural(passed, 'check')} passed, ${failed} failed`); help.push(`Checks: ${passed} passed, ${failed} failed`); }
  else if (passed > 0) { const s = `${plural(passed, 'check')} passed`; parts.push(s); help.push(`Checks: ${passed} passed`); }
  else if (failed > 0) { const s = `${plural(failed, 'check')} failed`; parts.push(s); help.push(`Checks: ${failed} failed`); }
  if (diff) { parts.push(diff.split(' across ')[0]); help.push(`Diff: ${diff}`); }
  const directTok = Number(t?.tokens || t?.total_tokens || t?.usage?.total || 0);
  const aid = Number(t?.agent_id || 0), ag = aid && (agents || []).find(a => Number(a.id) === aid);
  const tokens = directTok > 0 ? directTok : Number(ag?.tokens || 0);
  if (tokens > 0) { parts.push(fmtTokens(tokens)); help.push(`Tokens: ${tokens.toLocaleString()}`); }
  const ci = parseObj(t.context_inject) || {}, trig = trigLabel(ci.trigger || ''), note = String(ci.note || '').trim();
  const rawIds = Array.isArray(ci.rule_ids) ? ci.rule_ids : (Array.isArray(ci.rules) ? ci.rules : []);
  const ids = rawIds.map(Number).filter(n => n > 0), ciCount = Math.max(ids.length, Number(ci.count || 0));
  if (ciCount > 0) { parts.push(`${plural(ciCount, 'rule')} applied`); help.push(`${plural(ciCount, 'active rule')} applied` + (trig ? ` (${trig})` : '')); }
  else if (trig) { parts.push(`context injected (${trig})`); help.push(`Trigger: ${trig}`); }
  else if (note) parts.push(note);
  if (note) help.push(note);
  return { line: parts.join('  '), help: help.join('\n'), warn: failed > 0 || errs > 0 };
}

const LOG_HIDDEN_WHO = new Set(['ui', 'view', 'view_html', 'view_state', 'dashboard', 'html', 'state', 'status', 'heartbeat', 'telemetry', 'debug', 'internal', 'tool_result', 'tool result', 'orchestrator', 'orchestrator input', 'session configuration', 'model input', 'monitor', 'context']);
const LOG_SKIP_TOOLS = new Set(['end_turn', 'ui', 'set_view_state']);
const isRawJsonBlob = raw => { const s = String(raw || '').trim(); if (!s || (s[0] !== '{' && s[0] !== '[')) return false; if (/^\{\s*"/.test(s)) return true; try { const v = JSON.parse(s); return Boolean(v && typeof v === 'object'); } catch { return false; } };
const isInternalUiHtml = raw => /^(?:<!doctype\b|<html\b|<head\b|<body\b|<style\b|<script\b|<div\s+class="v5-|<aside\s+id="v5-)/i.test(String(raw || '').trim());
const normLogKey = s => String(s || '').replace(/\s+/g, ' ').trim();
export function foldLogBlocks(list, { hidden, steps, clean, repTaskId = 0, rawSub = false, stepInfoFn = stepInfo } = {}) {
  const out = [], calls = new Map();
  let lastNonOwnerNorm = '';
  for (const r of list || []) {
    const who = String(r?.who || ''), rawTxt = String(r?.text || '').trim();
    if (!r || hidden?.has(who) || (!rawSub && LOG_HIDDEN_WHO.has(who)) || !rawTxt) continue;
    let row = r;
    const isStep = Boolean(steps?.has(who)), isStructured = who === 'image' || who === 'influence' || who === 'session input';
    if (!rawSub && !isStep && !isStructured) {
      const tx = who.startsWith('owner') ? rawTxt : stripTrailingEndTurn(rawTxt.replace(/<!--[\s\S]*?-->/g, '').trim());
      if (!tx) continue;
      if (!who.startsWith('owner')) {
        if (isRawJsonBlob(tx) || isInternalUiHtml(tx) || (tx.startsWith('{') && clean && !clean(tx))) continue;
        if (who === 'worker' && /^Task #\d+\b.*(?:blocker:|needs owner:)/.test(tx)) continue;
        const norm = normLogKey(tx);
        if (norm && (norm === lastNonOwnerNorm || normLogKey(out.at(-1)?.text) === norm)) continue;
        lastNonOwnerNorm = norm;
      } else lastNonOwnerNorm = '';
      row = tx === r.text ? r : { ...r, text: tx };
    }
    if (!isStep) {
      const item = repTaskId ? { ...row, task_id: row.task_id || repTaskId } : row;
      if (who === 'thinking' || who === 'thought') { const p = out.at(-1); if (p?.thinking) { p.entries.push(item); p.text += `\n\n${item.text}`; } else out.push({ id: item.id || out.length + 1, who: 'thinking', thinking: true, ...(item.task_id ? { task_id: item.task_id } : {}), at: Number(item.at || 0), text: item.text, entries: [item], durationMs: 0 }); }
      else out.push(item);
      continue;
    }
    if (!rawSub && (who === 'tool-item' || who === 'tool') && rawTxt.startsWith('{')) { try { const v = JSON.parse(rawTxt); if (LOG_SKIP_TOOLS.has(String(v.tool || v.command || v.type || '').toLowerCase())) continue; } catch {} }
    const st = stepInfoFn(row);
    if (!rawSub && (!st.label || isRawJsonBlob(st.label) || (st.label.startsWith('{') && clean && !clean(st.label)))) continue;
    if (st.key && calls.has(st.key)) { Object.assign(calls.get(st.key), st); continue; }
    const step = { ...st }; if (st.key) calls.set(st.key, step);
    if (!out.at(-1)?.steps) out.push({ id: row.id || out.length + 1, steps: [] });
    out.at(-1).steps.push(step);
  }
  for (const b of out) if (b.steps) b.summaryLabel = summarizeStepGroup(b.steps); else if (b.thinking) { const d = b.entries.reduce((n, e) => n + Math.max(0, Number(e.durationMs ?? e.duration_ms ?? 0)), 0), ts = b.entries.map(e => Number(e.at || 0)).filter(n => n > 0); b.durationMs = d > 0 ? d : (ts.length >= 2 ? Math.max(...ts) - Math.min(...ts) : 0); }
  return out;
}

export function renderOwnerMessagePartsHtml(text, esc, opts = {}) {
  let imgIdx = 0;
  const renderAtt = rawLine => {
    const m = rawLine.match(/^Attachment:\s*(.+)$/);
    if (!m) return null;
    const raw = m[1].trim(), base = raw.split('/').pop() || raw, fid = base.match(/^(\d+)-/)?.[1] || raw.match(/\/api\/files\/(\d+)/)?.[1];
    if ((fid || raw.startsWith('/api/files/')) && /\.(png|jpe?g|webp|gif|heic|svg)$/i.test(base)) {
      imgIdx += 1;
      const url = fid ? `/api/files/${fid}` : raw, nm = esc((fid ? base.slice(fid.length + 1) : base) || `Image ${imgIdx}`);
      return `<button type="button" class="attachment attachment-img" title="${nm} (Click to view)" onclick="openLightbox('${url}','${nm}')">Image ${imgIdx}</button>`;
    }
    return `<span class="attachment">${esc(base)}</span>`;
  };
  return String(text || '').split(/\n\n+/).map(p => {
    const lines = p.split('\n');
    if (lines.some(l => /^Attachment:\s*.+$/.test(l.trim()))) {
      const out = []; let chips = [];
      const flush = () => { if (chips.length) { out.push(`<div style="display:flex;flex-wrap:wrap;gap:5px;margin:4px 0">${chips.join('')}</div>`); chips = []; } };
      for (const l of lines) { const att = renderAtt(l.trim()); if (att) chips.push(att); else { flush(); if (l.trim()) out.push(`<div>${esc(l)}</div>`); } }
      flush(); return out.join('');
    }
    const quoted = extractOwnerQuote(p);
    if (quoted !== null) {
      const fuMatch = quoted.match(/^Follow up on [“"](.+)[”"]$/);
      if (fuMatch) {
        const fuTitle = fuMatch[1].trim(), tid = Number(opts?.taskId || 0);
        const clickAttr = tid > 0 ? `onclick="openPanelTask(${tid})"` : `data-quote="${esc(quoted)}" onclick="openQuotePreview(this.dataset.quote)"`;
        const tip = tid > 0 ? `Associated task: ${fuTitle} (Click to open)` : `Associated task: ${fuTitle}`;
        return `<button type="button" class="v5-task-assoc-chip"${tid > 0 ? ` data-task-assoc="${tid}"` : ''} ${clickAttr} title="${esc(tip)}" style="display:inline-flex;align-items:center;gap:5px;max-width:100%;padding:2px 8px;border-radius:6px;border:1px solid rgba(91,155,248,.48);background:var(--honey-surface);color:var(--fg);font:500 var(--t-meta)/1.4 var(--sans);cursor:pointer;margin:2px 0"><span aria-hidden="true" style="color:var(--honey);flex:none">↩</span><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(quoteMiddleEllipsis(fuTitle, 38) || 'Task')}</span></button>`;
      }
      return `<button type="button" data-quote="${esc(quoted)}" onclick="openQuotePreview(this.dataset.quote)" title="Click to view full quote" style="display:inline-flex;align-items:center;gap:4px;max-width:100%;padding:2px 8px;border-radius:6px;border:1px solid rgba(91,155,248,.42);background:var(--honey-surface);color:var(--fg);font:var(--t-meta)/1.4 var(--sans);cursor:pointer;margin:2px 0"><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;opacity:.92">${esc(quoteMiddleEllipsis(quoted) || 'Quote')}</span></button>`;
    }
    return `<div>${esc(p)}</div>`;
  }).join('');
}

export function createImageLightboxController({ dlg, stage, img, outBtn, pctBtn, inBtn, nativeBtn, prevBtn, nextBtn, countEl, commentBtn, onComment, delegateRoot = '#v5-root, #view' } = {}) {
  const lb = { zoom: 1, panX: 0, panY: 0, fitW: 0, fitH: 0, nativeZoom: 2, maxZoom: 6, dragging: false, moved: false, justDragged: false, startX: 0, startY: 0, basePanX: 0, basePanY: 0, pointers: new Map(), pinchDist: 0, pinchZoom: 1, items: [], index: 0 };
  let lastTrigger = null;
  const vp = () => [globalThis.innerWidth || 1280, globalThis.innerHeight || 800], isIcon = s => /(?:^|\/)icon\.png(?:$|\?)/i.test(String(s || ''));
  const collectItems = (el, src, title) => {
    const scope = el?.closest?.('.task-ws, .v5-task-ov-inner, .v5-amsg-body, .md-rich, .v5-logs-wrap, #view');
    if (!scope?.querySelectorAll) return { items: [{ src, title }], index: 0 };
    const seen = new Set(), items = [];
    for (const node of scope.querySelectorAll('img')) { const u = (!node.closest?.('.v5-brand, .hive-pill, .empty, #img-lightbox') && (node.currentSrc || node.getAttribute?.('src'))) || ''; if (u && !isIcon(u) && !seen.has(u)) { seen.add(u); items.push({ src: u, title: node.alt || node.getAttribute?.('alt') || 'Image' }); } }
    if (!items.length) return { items: [{ src, title }], index: 0 };
    const idx = items.findIndex(x => x.src === src || x.src.endsWith(src) || src.endsWith(x.src));
    if (idx < 0) { items.unshift({ src, title }); return { items, index: 0 }; }
    return { items, index: idx };
  };
  const updateNav = () => { const m = lb.items.length > 1; if (prevBtn) prevBtn.hidden = !m; if (nextBtn) nextBtn.hidden = !m; if (countEl) { countEl.hidden = !m; countEl.textContent = m ? `${lb.index + 1} / ${lb.items.length}` : ''; } };
  const measure = () => { if (!img) return; const [vw, vh] = vp(), m = lightboxNativeZoom({ naturalWidth: img.naturalWidth, naturalHeight: img.naturalHeight, viewportWidth: vw, viewportHeight: vh }); lb.fitW = img.offsetWidth > 0 ? img.offsetWidth : m.fitW; lb.fitH = img.offsetHeight > 0 ? img.offsetHeight : m.fitH; lb.nativeZoom = m.nativeZoom; lb.maxZoom = m.maxZoom; };
  const apply = (instant = false) => {
    if (!img) return; const [vw, vh] = vp(), c = clampLightboxPan({ zoom: lb.zoom, panX: lb.panX, panY: lb.panY, fitW: lb.fitW, fitH: lb.fitH, viewportWidth: vw, viewportHeight: vh });
    lb.panX = c.panX; lb.panY = c.panY; if (lb.zoom <= 1.001) { lb.zoom = 1; lb.panX = 0; lb.panY = 0; }
    img.classList.toggle('zoomed', lb.zoom > 1.01); img.classList.toggle('dragging', lb.dragging); img.classList.toggle('pinching', instant && !lb.dragging);
    img.style.transform = `translate3d(${lb.panX.toFixed(2)}px,${lb.panY.toFixed(2)}px,0) scale(${lb.zoom.toFixed(4)})`;
    if (pctBtn) pctBtn.textContent = lb.zoom <= 1.01 ? 'Fit' : `${Math.round(lb.zoom * 100)}%`;
    if (nativeBtn) { nativeBtn.textContent = (img.naturalWidth > 0 && lb.fitW > 0 && (img.naturalWidth / lb.fitW) > 1.05) ? '1:1' : '2×'; nativeBtn.classList.toggle('on', lb.zoom > 1.01 && Math.abs(lb.zoom - lb.nativeZoom) < 0.08); }
  };
  const reset = () => { lb.zoom = 1; lb.panX = 0; lb.panY = 0; lb.dragging = false; apply(false); };
  const zoomTo = (nextZoom, cx = vp()[0] / 2, cy = vp()[1] / 2, instant = false) => { if (!lb.fitW) measure(); const [vw, vh] = vp(), r = zoomLightboxAt({ zoom: lb.zoom, panX: lb.panX, panY: lb.panY, nextZoom, cursorX: cx, cursorY: cy, centerX: vw / 2, centerY: vh / 2, fitW: lb.fitW, fitH: lb.fitH, viewportWidth: vw, viewportHeight: vh, maxZoom: lb.maxZoom }); lb.zoom = r.zoom; lb.panX = r.panX; lb.panY = r.panY; apply(instant); };
  const showCurrent = () => { const cur = lb.items[lb.index]; if (!cur || !img) return; img.alt = cur.title || 'Photo'; img.src = cur.src; reset(); updateNav(); if (img.complete && img.naturalWidth > 0) { measure(); apply(true); } };
  const step = delta => { if (lb.items.length < 2) return false; lb.index = (lb.index + (delta > 0 ? 1 : -1) + lb.items.length) % lb.items.length; showCurrent(); return true; };
  const open = (src, title = 'Photo', items = null, startIndex = -1) => {
    if (!dlg || !img || !src) return; lb.pointers.clear(); lb.dragging = false; lb.moved = false; lb.justDragged = false;
    if (Array.isArray(items) && items.length) { lb.items = items.map(x => typeof x === 'string' ? { src: x, title: 'Image' } : { src: x.src, title: x.title || 'Image' }).filter(x => x.src); lb.index = startIndex >= 0 && startIndex < lb.items.length ? startIndex : Math.max(0, lb.items.findIndex(x => x.src === src)); }
    else { const col = collectItems(lastTrigger || globalThis.event?.target || null, src, title); lb.items = col.items; lb.index = col.index; }
    lastTrigger = null; showCurrent(); if (!dlg.open) dlg.showModal();
  };
  if (img && dlg) {
    img.addEventListener('load', () => { measure(); reset(); });
    dlg.addEventListener('click', e => { if (!lb.justDragged && !e.target.closest('#lb-img, .lb-controls, .lb-nav')) { e.preventDefault(); e.stopPropagation(); dlg.close(); } });
    img.addEventListener('click', e => { if (lb.justDragged) return; e.stopPropagation(); measure(); zoomTo(lb.zoom > 1.01 ? 1 : lb.nativeZoom, e.clientX, e.clientY, false); });
    dlg.addEventListener('wheel', e => { if (!dlg.open) return; e.preventDefault(); e.stopPropagation(); zoomTo(lb.zoom * Math.exp(-e.deltaY * (e.ctrlKey ? 0.012 : 0.0028)), e.clientX, e.clientY, true); }, { passive: false });
    stage?.addEventListener('pointerdown', e => { if (e.target.closest('.lb-controls, .lb-nav')) return; lb.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY }); if (lb.pointers.size === 2) { const [p1, p2] = [...lb.pointers.values()]; lb.pinchDist = Math.max(1, Math.hypot(p2.x - p1.x, p2.y - p1.y)); lb.pinchZoom = lb.zoom; lb.dragging = false; lb.moved = true; return; } if (e.target === img && lb.zoom > 1.01) { lb.startX = e.clientX; lb.startY = e.clientY; lb.basePanX = lb.panX; lb.basePanY = lb.panY; lb.moved = false; img.setPointerCapture?.(e.pointerId); } });
    stage?.addEventListener('pointermove', e => { if (!lb.pointers.has(e.pointerId)) return; lb.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY }); if (lb.pointers.size === 2 && lb.pinchDist > 0) { const [p1, p2] = [...lb.pointers.values()]; zoomTo(lb.pinchZoom * (Math.max(1, Math.hypot(p2.x - p1.x, p2.y - p1.y)) / lb.pinchDist), (p1.x + p2.x) / 2, (p1.y + p2.y) / 2, true); return; } if (lb.pointers.size === 1 && lb.zoom > 1.01 && (e.buttons || e.pointerType === 'touch')) { const dx = e.clientX - lb.startX, dy = e.clientY - lb.startY; if (!lb.moved && Math.hypot(dx, dy) > 4) { lb.moved = true; lb.dragging = true; } if (lb.dragging) { lb.panX = lb.basePanX + dx; lb.panY = lb.basePanY + dy; apply(true); } } });
    const endPtr = e => { lb.pointers.delete(e.pointerId); if (lb.pointers.size < 2) lb.pinchDist = 0; if (!lb.pointers.size) { if (lb.moved) { lb.justDragged = true; setTimeout(() => { lb.justDragged = false; }, 0); } lb.dragging = false; lb.moved = false; img.classList.remove('dragging', 'pinching'); } };
    stage?.addEventListener('pointerup', endPtr); stage?.addEventListener('pointercancel', endPtr);
    outBtn?.addEventListener('click', e => { e.stopPropagation(); zoomTo(lb.zoom / 1.35); }); inBtn?.addEventListener('click', e => { e.stopPropagation(); zoomTo(lb.zoom * 1.35); });
    pctBtn?.addEventListener('click', e => { e.stopPropagation(); measure(); lb.zoom > 1.01 ? reset() : zoomTo(lb.nativeZoom); }); nativeBtn?.addEventListener('click', e => { e.stopPropagation(); measure(); (lb.zoom > 1.01 && Math.abs(lb.zoom - lb.nativeZoom) < 0.08) ? reset() : zoomTo(lb.nativeZoom); });
    prevBtn?.addEventListener('click', e => { e.stopPropagation(); step(-1); }); nextBtn?.addEventListener('click', e => { e.stopPropagation(); step(1); });
    commentBtn?.addEventListener('click', e => { e.stopPropagation(); const cur = lb.items[lb.index]; if (!cur || !onComment) return; dlg.close(); onComment(cur); });
    dlg.addEventListener('close', () => { lb.pointers.clear(); reset(); });
    globalThis.addEventListener?.('resize', () => { if (dlg.open) { measure(); apply(true); } });
    globalThis.document?.addEventListener('keydown', e => {
      if (!dlg.open) return;
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); dlg.close(); }
      else if (e.key === '+' || e.key === '=') { e.preventDefault(); zoomTo(lb.zoom * 1.35); }
      else if (e.key === '-' || e.key === '_') { e.preventDefault(); zoomTo(lb.zoom / 1.35); }
      else if (e.key === '0') { e.preventDefault(); reset(); }
      else if (e.key === '1') { e.preventDefault(); measure(); (lb.zoom > 1.01 && Math.abs(lb.zoom - lb.nativeZoom) < 0.08) ? reset() : zoomTo(lb.nativeZoom); }
      else if (lb.zoom <= 1.01 && lb.items.length > 1 && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) { e.preventDefault(); e.stopPropagation(); step(e.key === 'ArrowLeft' ? -1 : 1); }
      else if (lb.zoom > 1.01 && ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) { e.preventDefault(); e.stopPropagation(); lb.panX += e.key === 'ArrowLeft' ? 80 : e.key === 'ArrowRight' ? -80 : 0; lb.panY += e.key === 'ArrowUp' ? 80 : e.key === 'ArrowDown' ? -80 : 0; apply(false); }
    }, true);
    if (typeof globalThis !== 'undefined') globalThis.__hiveLightboxState = () => ({ open: dlg.open, zoom: lb.zoom, panX: lb.panX, panY: lb.panY, nativeZoom: lb.nativeZoom, index: lb.index, count: lb.items.length });
  }
  globalThis.document?.addEventListener('click', e => { lastTrigger = e.target; }, true);
  globalThis.document?.addEventListener('click', e => { const t = e.target?.tagName === 'IMG' ? e.target : null; if (!t || !t.closest(delegateRoot) || t.closest('.v5-brand, .hive-pill, .empty, [onclick*="openLightbox"], #img-lightbox')) return; const src = t.currentSrc || t.getAttribute('src') || ''; if (!src || isIcon(src)) return; e.preventDefault(); e.stopPropagation(); lastTrigger = t; open(src, t.alt || 'Image'); });
  return { open, step, reset, zoomTo };
}
const agentKindLabel = k => ({ fact: 'Fact', artifact: 'Artifact', question: 'Question', lock_release: 'Lock release', dependency: 'Dependency', handoff: 'Handoff' }[String(k || '').trim().toLowerCase()] || (String(k || '').trim() ? String(k).trim().replace(/_/g, ' ').replace(/^./, c => c.toUpperCase()) : 'Handoff'));
export function parseAgentMessage(row, { text, resolveTask, currentProject = '' } = {}) {
  const who = String(row?.who || '').trim(), whoLow = who.toLowerCase();
  if (!whoLow || whoLow.startsWith('owner') || ['influence', 'image', 'session input', 'thinking', 'tool', 'tool-item', 'command', 'files', 'subagent', 'progress', 'gate'].includes(whoLow)) return null;
  const raw = String(text ?? row?.text ?? '').trim();
  if (!raw) return null;
  const curProj = String(currentProject || '').trim().toLowerCase();
  const resolveSender = (id, explicitSub, inlineTitle, fb) => {
    const t = id > 0 && resolveTask ? resolveTask(id) : null;
    const sameProj = Boolean(curProj && t && String(t.project || '').trim().toLowerCase() === curProj);
    const isSub = Boolean(explicitSub || (t && (t.is_subagent === true || Number(t.parent_task_id || 0) > 0 || Number(t.effective_parent_task_id || 0) > 0 || t.agent_role === 'subagent' || t.mode === 'subagent' || (sameProj && String(t.title || '').trim()))));
    const inl = String(inlineTitle || '').trim();
    const lbl = inl || String((isSub || sameProj) ? (t?.title || t?.session_title || '') : (t?.session_title || t?.title || '')).trim() || (id > 0 ? (isSub ? `Subagent #${id}` : `Worker #${id}`) : fb);
    return { senderLabel: lbl, isSubagent: isSub };
  };
  let m = raw.match(/^\[handoff:([a-z0-9_-]+)\s+from\s+(subagent|worker|agent)\s+#(\d+)(?:\s+\(([^)\n]+)\))?\]:\s*([\s\S]*)$/i);
  if (m) { const id = Number(m[3]) || 0, s = resolveSender(id, m[2].toLowerCase() === 'subagent', m[4], 'Agent'); return { sourceTaskId: id, ...s, kindLabel: agentKindLabel(m[1]), body: m[5].trim() || raw }; }
  if ((m = raw.match(/^Handoff\s+\[([a-z0-9_-]+)\]\s+from\s+(?:(subagent|worker)\s+)?#(\d+):\s*([\s\S]*)$/i))) { const id = Number(m[3]) || 0, s = resolveSender(id, (m[2] || '').toLowerCase() === 'subagent', '', 'Agent'); return { sourceTaskId: id, ...s, kindLabel: agentKindLabel(m[1]), body: m[4].trim() || raw }; }
  if ((m = raw.match(/^Message from handoff:\s*([\s\S]*)$/i))) return { sourceTaskId: 0, senderLabel: 'Agent', isSubagent: false, kindLabel: 'Handoff', body: m[1].trim() || raw };
  if (whoLow === 'hive-dependency') { const id = Number(raw.match(/\bDependency\s+#(\d+)/i)?.[1] || 0); return { sourceTaskId: id, ...resolveSender(id, false, '', 'Hive dependency'), kindLabel: 'Dependency', body: raw }; }
  if (whoLow === 'handoff' || whoLow.startsWith('worker #')) {
    const subM = whoLow === 'handoff' ? raw.match(/\bSubagent\s+#(\d+)(?:\s+\(([^)\n]+)\))?/i) : null;
    const id = Number(who.match(/^worker\s+#(\d+)/i)?.[1] || subM?.[1] || 0);
    return { sourceTaskId: id, ...resolveSender(id, Boolean(subM), subM?.[2] || '', 'Agent'), kindLabel: 'Handoff', body: raw };
  }
  return null;
}
export function renderAgentMessageHtml(msg, { time = '', renderBody, esc = s => String(s ?? ''), openFn = 'openAgentView' } = {}) {
  if (!msg) return '';
  const tid = Number(msg.sourceTaskId) > 0 ? Number(msg.sourceTaskId) : 0, fn = /^[a-zA-Z_$][\w$]*$/.test(openFn) ? openFn : 'openAgentView';
  const showKind = String(msg.kindLabel || '').trim().toLowerCase() === 'question', kind = showKind ? `<span class="v5-amsg-kind">${esc(msg.kindLabel)}</span>` : '', ts = time ? `<time class="v5-amsg-time">${esc(time)}</time>` : '';
  const prefix = msg.isSubagent ? 'From subagent' : 'Message from agent';
  const inner = `<span class="v5-amsg-lbl">${prefix}</span><span class="v5-amsg-sender">${esc(msg.senderLabel)}</span>`;
  const lead = tid > 0 ? `<button type="button" class="v5-amsg-nav" onclick="${fn}(${tid})" title="${esc(`${msg.isSubagent ? 'Open subagent' : 'Open agent'}: ${msg.senderLabel}`)}">${inner}</button>` : inner;
  const end = ts ? `<span class="v5-amsg-end">${ts}</span>` : '';
  const body = renderBody ? renderBody(msg.body) : `<div class="md-rich"><p>${esc(msg.body)}</p></div>`;
  return `<article class="v5-amsg" role="note" aria-label="${prefix} ${esc(msg.senderLabel)}"><header class="v5-amsg-hd">${lead}${kind}${end}</header><div class="v5-amsg-body">${body}</div></article>`;
}
