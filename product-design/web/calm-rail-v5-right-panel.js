// Unified right-side inspector panel for Hive Web/Mobile: Subagents, Files/Docs, Changes, and Browser.
import { cleanLabel, isSubWorking, isSubError, isSubOwnerWaiting, subNeedsLabel, matchSubagentRef, statusIconHtml, hasStructuredReviewFields, resolveReviewFields, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, buildStructuredReviewPayload } from './calm-rail-v5-model.js';

const CHECK_SVG = `<svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>`;
const srDrafts = new Map(), srSubmitted = new Map(), srErrShown = new Set(), srBusy = new Set(), srKey = (tid, cid) => `${+tid || 0}:${cid || ''}`;
export const getStructuredDraft = (tid, clarify) => ({ ...defaultStructuredAnswers(clarify?.fields || []), ...(srDrafts.get(srKey(tid, clarify?.id)) || {}) });
export function structuredReviewHtml({ task, clarify, values = null, submitted = null, submitting = false, showValidation = false, esc }) {
  if (!hasStructuredReviewFields(clarify)) return '';
  const tid = +(task?.id || clarify?.task_id || 0), cid = String(clarify?.id || ''), key = srKey(tid, cid), cur = values || getStructuredDraft(tid, clarify), subTxt = submitted ?? srSubmitted.get(key) ?? null, busy = submitting || srBusy.has(key), showErr = showValidation || srErrShown.has(key);
  if (subTxt) return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Submitted review"><div class="v5-pad v5-col" style="gap:8px"><div style="display:flex;align-items:center;gap:8px;font-weight:500;color:var(--good)">${CHECK_SVG}<span>Response sent</span></div><div class="v5-muted" style="white-space:pre-wrap">${esc(subTxt)}</div></div></section>`;
  const entries = resolveReviewFields(clarify.fields, cur), { valid, missing } = validateStructuredReview(clarify.fields, cur), missIds = new Set(missing.map(m => m.id)), mod = isStructuredReviewModified(clarify.fields, cur), q = String(clarify.question || task?.need || 'Review details before proceeding').trim(), why = String(clarify.why || '').trim(), safe = v => JSON.stringify(v).replace(/"/g, '&quot;'), tip = h => h ? ` title="${esc(h)}"` : '';
  const rows = entries.map(({ f, val }) => {
    const err = showErr && missIds.has(f.id) ? '<div class="sr-error">Required before sending.</div>' : '';
    if (f.kind === 'choice' || f.kind === 'multi') { const sel = f.kind === 'multi' ? new Set(val) : null; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><span class="v5-meta"${tip(f.hint)}>${esc(f.label)}</span><div class="sr-choices" role="${f.kind === 'multi' ? 'group' : 'radiogroup'}" aria-label="${esc(f.label)}">${f.options.map(o => `<button type="button" class="sr-opt" data-sr-choice="${esc(f.id)}" aria-pressed="${f.kind === 'multi' ? (sel.has(o.value) || sel.has(o.label)) : (val === o.value || val === o.label)}"${tip(o.detail || f.hint)} onclick="window.${f.kind === 'multi' ? '__hiveSrMulti' : '__hiveSrSet'}?.(${tid},${safe(cid)},${safe(f.id)},${safe(o.value)})">${esc(o.label)}</button>`).join('')}</div>${err}</div>`; }
    if (f.kind === 'toggle' || f.kind === 'confirm') { const tg = f.kind === 'toggle'; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><button type="button" class="${tg ? 'sr-trow' : 'sr-crow'}" role="${tg ? 'switch' : 'checkbox'}" aria-checked="${val}"${tip(f.hint)} onclick="window.__hiveSrSet?.(${tid},${safe(cid)},${safe(f.id)},${!val})">${tg ? `<span>${esc(f.label)}</span><span class="sr-sw" aria-hidden="true"></span>` : `<span class="sr-cbox" aria-hidden="true">${CHECK_SVG}</span><span>${esc(f.label)}</span>`}</button>${err}</div>`; }
    const fid = `sr-inp-${tid}-${f.id.replace(/[^a-zA-Z0-9_-]/g, '_')}`, ph = f.placeholder || f.hint || '', ext = f.url ? `<a class="v5-link" href="${esc(f.url)}" target="_blank" rel="noopener">${esc(f.urlLabel)} ↗</a>` : '';
    const ctrl = f.multiline ? `<textarea id="${fid}" class="sr-textarea${err ? ' invalid' : ''}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">${esc(val)}</textarea>` : `<input id="${fid}" type="text" class="sr-input${f.mono ? ' mono' : ''}${err ? ' invalid' : ''}" value="${esc(val)}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">`;
    return `<div class="sr-field" data-sr-field="${esc(f.id)}"><div class="v5-flex-sb"><label class="v5-meta" for="${fid}"${tip(f.hint)}>${esc(f.label)}</label>${ext}</div>${ctrl}${err}</div>`;
  }).join('');
  const cta = clarify.submit_label || (mod ? 'Confirm & send' : 'Approve defaults'), foot = valid ? (mod ? 'Ready to send changes' : 'Defaults pre-filled') : `${missing.length} required ${missing.length === 1 ? 'field' : 'fields'} remaining`;
  return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Structured review"><div class="sr-head v5-flex-sb"><div><h3 class="v5-h2">${esc(q)}</h3>${why && why.toLowerCase() !== q.toLowerCase() ? `<p class="v5-muted" style="margin:6px 0 0">${esc(why)}</p>` : ''}</div><span class="v5-meta">${entries.length} ${entries.length === 1 ? 'field' : 'fields'}</span></div><div class="v5-col" style="gap:0">${rows}</div><div class="sr-footer v5-flex-sb"><span class="v5-meta">${esc(foot)}</span><div class="v5-acts">${mod ? `<button type="button" class="v5-qbtn" onclick="window.__hiveSrReset?.(${tid},${safe(cid)})">Reset defaults</button>` : ''}<button type="button" class="v5-pbtn${valid ? '' : ' pending'}" data-sr-submit="1" data-primary="1" ${busy ? 'disabled' : ''} onclick="window.__hiveSrSubmit?.(${tid},${safe(cid)})">${busy ? 'Sending…' : esc(cta)}</button></div></div></section>`;
}
export function bindStructuredReviewHandlers({ api, getClarify, onSubmitted, note, rerender }) {
  if (typeof globalThis === 'undefined') return;
  const setD = (tid, cid, fn) => { const k = srKey(tid, cid), c = getClarify(tid), nxt = fn(getStructuredDraft(tid, c), c); srDrafts.set(k, nxt); return { k, c, nxt }; };
  Object.assign(globalThis, {
    __hiveSrSet: (tid, cid, fid, val) => { setD(tid, cid, cur => ({ ...cur, [fid]: val })); rerender(); },
    __hiveSrMulti: (tid, cid, fid, val) => { setD(tid, cid, cur => { const a = Array.isArray(cur[fid]) ? [...cur[fid]] : []; return { ...cur, [fid]: a.includes(val) ? a.filter(x => x !== val) : [...a, val] }; }); rerender(); },
    __hiveSrInput: (tid, cid, fid, val) => { const { c, nxt } = setD(tid, cid, cur => ({ ...cur, [fid]: val })), card = globalThis.document?.querySelector?.(`#structured-review[data-task-id="${tid}"]`); if (card && c?.fields) { const { valid, missing } = validateStructuredReview(c.fields, nxt), mod = isStructuredReviewModified(c.fields, nxt), b = card.querySelector('[data-sr-submit]'), m = card.querySelector('.sr-footer .v5-meta'); if (b) { b.textContent = c.submit_label || (mod ? 'Confirm & send' : 'Approve defaults'); b.classList.toggle('pending', !valid); } if (m) m.textContent = valid ? (mod ? 'Ready to send changes' : 'Defaults pre-filled') : `${missing.length} required ${missing.length === 1 ? 'field' : 'fields'} remaining`; } },
    __hiveSrReset: (tid, cid) => { srDrafts.delete(srKey(tid, cid)); srErrShown.delete(srKey(tid, cid)); rerender(); },
    __hiveSrSubmit: async (tid, cid) => { const c = getClarify(tid), k = srKey(tid, cid); if (!hasStructuredReviewFields(c) || srBusy.has(k)) return; const vals = getStructuredDraft(tid, c), chk = validateStructuredReview(c.fields, vals); if (!chk.valid) { srErrShown.add(k); rerender(); globalThis.document?.querySelector?.(`[data-sr-field="${chk.missing[0]?.id}"] input,[data-sr-field="${chk.missing[0]?.id}"] textarea`)?.focus?.(); return; } const payload = buildStructuredReviewPayload(c.fields, vals); srBusy.add(k); rerender(); try { await api(`/api/tasks/${+tid}/clarify`, { ...payload, choice: payload.answer }, 'POST', { idempotent: true }); srSubmitted.set(k, payload.answer); srDrafts.delete(k); srErrShown.delete(k); onSubmitted?.(+tid, payload); } catch (e) { note?.(e.message || 'Could not send response.'); } finally { srBusy.delete(k); rerender(); } },
  });
}

export function renderContextMenuHtml(ctx) {
  if (!ctx) return '';
  const canPause = ctx.status === 'working' || ctx.status === 'open';
  const hasTask = Number(ctx.taskId || 0) > 0;
  const isProj = ctx.kind === 'project';
  const x = Math.max(8, Math.round(Number(ctx.x) || 12)), y = Math.max(8, Math.round(Number(ctx.y) || 12));
  const marItem = isProj && Number(ctx.unreadDone || 0) > 0 && ctx.slug
    ? `<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="mark-all-read">Mark all read (${Number(ctx.unreadDone)})</button><div class="v5-ctx-sep"></div>`
    : '';
  const openProjItem = isProj && !hasTask ? '<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="open-project">Open project</button>' : '';
  const copyPathItem = isProj && ctx.path ? '<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="copy-path">Copy folder path</button>' : '';
  const archiveProjItem = isProj ? '<div class="v5-ctx-sep"></div><button type="button" class="v5-ctx-item danger" role="menuitem" data-v5-ctx-act="archive-project">Archive project…</button>' : '';
  return `<div class="v5-ctx-scrim" data-v5-ctx-close="backdrop"></div><div id="v5-ctx-menu" class="v5-ctx-menu" role="menu" aria-label="Session actions" style="left:${x}px;top:${y}px">${marItem}${openProjItem}${hasTask ? `<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="${canPause ? 'pause' : 'resume'}">${canPause ? 'Pause session' : 'Resume session'}</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="pin">${ctx.pinned ? 'Unpin from Home' : 'Pin to Home'}</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="rename">Rename session…</button>` : ''}${copyPathItem}${!ctx.hasFolder && hasTask ? '<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="assign-folder">Assign folder → Project…</button>' : ''}${hasTask ? '<div class="v5-ctx-sep"></div><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-mac">Run Local on Mac</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-vm">Hand off to Cloud VM</button><div class="v5-ctx-sep"></div><button type="button" class="v5-ctx-item danger" role="menuitem" data-v5-ctx-act="retire">Retire session…</button>' : (isProj || marItem ? '' : '<div class="v5-rgrp-hd">No active session yet</div>')}${archiveProjItem}</div>`;
}

export function renderAlwaysOnOverviewHtml({ alwaysOn = [], tasks = [], now = Date.now(), esc }) {
  const pts = Array.from({ length: 7 }, (_, i) => { const d = 6 - i, s = now - (d + 1) * 864e5, e = now - d * 864e5; return { lbl: new Date(e).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }), val: tasks.filter(t => t.updated >= s && t.updated < e).length }; }), maxV = Math.max(5, ...pts.map(p => p.val)), cs = pts.map((p, i) => ({ ...p, x: 40 + (i / 6) * 520, y: 140 - (p.val / maxV) * 120 }));
  const watchCnt = alwaysOn.filter(a => a.status !== 'paused').length;
  const rows = alwaysOn.length
    ? alwaysOn.map(a => `<button type="button" class="v5-srow" data-v5-alwayson="${esc(a.id)}" title="${esc(a.name || a.id)}"><span class="v5-dot${a.status !== 'paused' ? ' good' : ''}"></span><span class="v5-trunc">${esc(cleanLabel(a.name || a.id))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap"><span class="v5-meta">${esc(a.last_run_at ? agoShort(now, a.last_run_at) : (a.status_label || a.status || 'Watching'))}</span><span class="v5-chev">${CHEV}</span></span></button>`).join('')
    : '<div class="v5-pad"><span class="v5-muted">No background monitors running.</span></div>';
  return `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Always-On</h1><span class="v5-muted">${watchCnt} watching</span></div><div class="v5-card" style="margin-bottom:22px">${rows}</div><div class="v5-card v5-pad"><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Tasks updated (7 days)</h2><span class="v5-meta">${pts.reduce((a, p) => a + p.val, 0)} total</span></div><svg viewBox="0 0 600 166" style="width:100%;height:166px;display:block" role="img" aria-label="7 day tasks chart"><line x1="40" y1="20" x2="560" y2="20" stroke="#23262f"/><line x1="40" y1="140" x2="560" y2="140" stroke="#353a47"/><polyline points="${cs.map(c => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ')}" fill="none" stroke="#5b9bf8" stroke-width="1.6"/>${cs.map(c => `<rect x="${(c.x - 3.5).toFixed(1)}" y="${(c.y - 3.5).toFixed(1)}" width="7" height="7" fill="#5b9bf8"/><text x="${c.x.toFixed(1)}" y="158" text-anchor="middle" fill="#6b7280" font-size="12" font-family="Inter,sans-serif">${esc(c.lbl)}</text>`).join('')}</svg></div></div>`;
}

export function renderAlwaysOnDetailHtml({ alwaysOn = [], alwaysOnId = 'orchestrator', orchestratorLogsHtml = '', now = Date.now(), esc }) {
  const aid = alwaysOnId || 'orchestrator';
  const a = alwaysOn.find(x => x.id === aid) || { id: aid, name: aid === 'orchestrator' ? 'Orchestrator' : (aid === 'continuous_indexer' ? 'Index My Life (Continuous)' : (aid === 'consolidation_manager' ? 'Consolidation Manager' : aid)), status: 'watching', status_label: 'Watching', summary: '' };
  const stLbl = a.status_label || a.status || 'Watching';
  const isPaused = a.status === 'paused', isBusy = ['working', 'consolidating', 'indexing'].includes(a.status);
  let topActs = `<span class="v5-meta"><span class="v5-dot${isPaused ? '' : (isBusy ? ' cobalt' : ' good')}" style="display:inline-block;margin-right:6px"></span>${esc(stLbl)}</span>`;
  let detailHtml = '';
  const rowHtml = (title, right, attrs, lead) => `<button type="button" class="v5-srow" ${attrs} title="${esc(title)}">${lead}<span class="v5-trunc">${esc(cleanLabel(title))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${right}<span class="v5-chev">${CHEV}</span></span></button>`;
  if (aid === 'consolidation_manager') {
    topActs += `<button type="button" class="v5-pbtn" data-v5-run-consolidation="1">Run now</button>`;
    const hist = Array.isArray(a.history) ? a.history : [];
    detailHtml = `<div class="v5-grid3" style="margin-bottom:20px"><div class="v5-card v5-pad"><div class="v5-meta">Pending events</div><div class="v5-h2" style="margin-top:4px">${Number(a.pending_events || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Open decisions</div><div class="v5-h2" style="margin-top:4px">${Number(a.open_decisions || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Last run</div><div class="v5-h2" style="margin-top:4px">${esc(a.last_run_at ? agoShort(now, a.last_run_at) : 'Not yet')}</div></div></div><section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Recent passes</h2><button type="button" class="v5-link" data-v5-view="knowledge">Open Knowledge Base</button></div><div class="v5-card">${hist.length ? hist.map(h => `<div class="v5-srow"><span class="v5-dot${h.llm_error ? ' alert' : ' good'}"></span><span class="v5-trunc">${esc(cleanLabel(h.summary_text || 'Consolidation pass'))}</span><span class="v5-meta">${esc(h.at ? agoShort(now, h.at) : '')}</span></div>`).join('') : '<div class="v5-pad"><span class="v5-muted">No consolidation passes recorded yet.</span></div>'}</div></section>`;
  } else if (aid === 'continuous_indexer') {
    const enabled = a.enabled !== undefined ? Boolean(a.enabled) : !isPaused;
    topActs += `<button type="button" class="v5-qbtn" data-v5-toggle-index-life="${enabled ? '0' : '1'}">${enabled ? 'Pause' : 'Resume'}</button><button type="button" class="v5-pbtn" data-v5-run-index-sync="1">Run sync</button>`;
    const gaps = Array.isArray(a.gaps) ? a.gaps : [], runs = Array.isArray(a.recent_runs) ? a.recent_runs : [];
    const gapsSec = gaps.length ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Open index gaps</h2><span class="v5-meta">${gaps.length}</span></div><div class="v5-card">${gaps.map(g => `<div class="v5-srow"><span class="v5-dot cobalt"></span><span class="v5-trunc">${esc(cleanLabel(g.summary || g.scope || 'Gap'))}</span><span class="v5-meta">${esc(g.updated ? agoShort(now, g.updated) : '')}</span></div>`).join('')}</div></section>` : '';
    detailHtml = `<div class="v5-grid3" style="margin-bottom:20px"><div class="v5-card v5-pad"><div class="v5-meta">Status</div><div class="v5-h2" style="margin-top:4px">${enabled ? 'Enabled' : 'Paused'}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Open gaps</div><div class="v5-h2" style="margin-top:4px">${Number(a.open_gaps || gaps.length)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Last run</div><div class="v5-h2" style="margin-top:4px">${esc(a.last_run_at ? agoShort(now, a.last_run_at) : 'Not yet')}</div></div></div>${gapsSec}<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Recent runs</h2>${a.active_task_id ? `<button type="button" class="v5-link" data-v5-task="${a.active_task_id}">Inspect active run</button>` : `<span class="v5-meta">${runs.length}</span>`}</div><div class="v5-card">${runs.length ? runs.map(r => rowHtml(r.title || 'Index My Life run', `<span class="v5-meta">${esc(r.updated ? agoShort(now, r.updated) : (r.status || ''))}</span>`, r.id ? `data-v5-task="${r.id}"` : '', `<span class="v5-dot${r.status === 'working' ? ' cobalt' : (r.status === 'done' ? ' good' : '')}"></span>`)).join('') : '<div class="v5-pad"><span class="v5-muted">No indexing runs recorded yet.</span></div>'}</div></section>`;
  } else {
    topActs += `<button type="button" class="v5-qbtn" data-v5-orch-refresh="1">Refresh</button>`;
    detailHtml = `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Orchestrator logs</h2></div><div class="v5-card v5-pad v5-logs-wrap">${orchestratorLogsHtml || '<span class="v5-muted">Loading orchestrator activity…</span>'}</div></section>`;
  }
  return `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-route="alwayson">Always-On</button><span>/</span><span class="v5-crumb-cur">${esc(a.name || aid)}</span></div><div class="v5-acts">${topActs}</div></div><div class="v5-canvas"><div style="margin-bottom:20px"><h1 class="v5-h1">${esc(a.name || aid)}</h1><div class="v5-muted" style="margin-top:6px">${esc(cleanLabel(a.summary || 'Monitoring workspace state'))}</div></div>${detailHtml}</div>`;
}

const ico = (b, sz = 14, sw = 1.7) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV = ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8);
const RP_IC = {
  close: ico('<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>', 14, 1.8),
  expand: ico('<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/>', 13, 1.8),
  collapse: ico('<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" y1="10" x2="21" y2="3"/><line x1="3" y1="21" x2="10" y2="14"/>', 13, 1.8),
  back: ico('<polyline points="15 18 9 12 15 6"/>', 14, 1.8),
  fwd: ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8),
  reload: ico('<polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/>', 13, 1.8),
  bookmark: ico('<path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>', 13, 1.8),
  crosshair: ico('<circle cx="12" cy="12" r="7"/><line x1="12" y1="2" x2="12" y2="6"/><line x1="12" y1="18" x2="12" y2="22"/><line x1="2" y1="12" x2="6" y2="12"/><line x1="18" y1="12" x2="22" y2="12"/>', 14, 1.8),
  ext: ico('<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/>', 13, 1.8),
  search: ico('<circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>', 13, 1.8),
  alert: ico('<path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>', 12, 1.8),
  file: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>', 14, 1.6),
  md: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="8" y1="13" x2="16" y2="13"/><line x1="8" y1="17" x2="13" y2="17"/>', 14, 1.6),
  folder: ico('<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>', 14, 1.6),
  chevRight: ico('<polyline points="9 18 15 12 9 6"/>', 13, 1.8),
  chevDown: ico('<polyline points="6 9 12 15 18 9"/>', 13, 1.8),
};

const RP_MIN_W = 320, RP_MAX_W = 860, RP_DEFAULT_W = 400, RP_W_KEY = 'hive.v5.rightPanelWidth', RP_OPEN_KEY = 'hive.v5.rightPanelOpen', RP_TAB_KEY = 'hive.v5.rightPanelTab', RP_TABS = ['subagents', 'files', 'changes', 'browser'];
const clampRpWidth = w => Math.min(RP_MAX_W, Math.max(RP_MIN_W, Math.round(Number(w) || RP_DEFAULT_W)));
const readStoredRpWidth = () => {
  try {
    const v = Number(globalThis.localStorage?.getItem?.(RP_W_KEY));
    return Number.isFinite(v) && v >= RP_MIN_W && v <= RP_MAX_W ? Math.round(v) : RP_DEFAULT_W;
  } catch { return RP_DEFAULT_W; }
};
const readStoredRpOpen = () => {
  try { return globalThis.localStorage?.getItem?.(RP_OPEN_KEY) === '1'; } catch { return false; }
};
const readStoredRpTab = () => {
  try {
    const v = String(globalThis.localStorage?.getItem?.(RP_TAB_KEY) || '');
    return RP_TABS.includes(v) ? v : 'subagents';
  } catch { return 'subagents'; }
};

const agoShort = (now, at) => {
  if (!at) return '';
  const m = Math.max(0, (now - at) / 60000);
  return m < 1 ? 'now' : m < 60 ? `${m | 0}m` : m < 1440 ? `${m / 60 | 0}h` : `${m / 1440 | 0}d`;
};

const fmtBytes = n => {
  const b = Number(n) || 0;
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1).replace(/\.0$/, '')} KB`;
  return `${(b / (1024 * 1024)).toFixed(1).replace(/\.0$/, '')} MB`;
};

const isMarkdownPath = p => /\.(?:md|markdown|mdx)$/i.test(String(p || ''));
const MENTION_EXTS = new Set([
  'md', 'markdown', 'mdx', 'txt', 'pdf', 'html', 'htm', 'sh', 'bash', 'zsh',
  'rs', 'swift', 'py', 'js', 'mjs', 'cjs', 'ts', 'tsx', 'jsx', 'svelte',
  'json', 'toml', 'yaml', 'yml', 'css', 'scss', 'sql', 'c', 'h', 'cpp', 'go',
  'java', 'kt', 'csv', 'tsv', 'xml', 'png', 'jpg', 'jpeg', 'webp', 'svg',
  'mp4', 'm4v', 'mov', 'webm', 'ogv', 'mp3', 'm4a', 'wav', 'ogg', 'flac', 'aac',
]);
const MENTION_RE = /(?<![A-Za-z0-9_@:/])((?:\.\/|\.\.\/|~\/|\/)?(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_][A-Za-z0-9_.-]*\.([A-Za-z0-9]{1,8}))(?![A-Za-z0-9_/])/g;

export function extractSessionMentionedFiles(tasks = []) {
  const seen = new Set(), out = [];
  for (const t of (Array.isArray(tasks) ? tasks.slice(0, 30) : [])) {
    const blob = [t?.outcome, t?.progress, t?.quote].filter(Boolean).join('\n');
    if (!blob) continue;
    MENTION_RE.lastIndex = 0;
    let m;
    while ((m = MENTION_RE.exec(blob))) {
      const p = m[1].replace(/^\.\//, ''), ext = m[2].toLowerCase();
      if (!MENTION_EXTS.has(ext)) continue;
      if (/^v?\d+(?:\.\d+)+$/i.test(p)) continue;
      const before = blob.slice(Math.max(0, m.index - 16), m.index).toLowerCase();
      if (before.includes('://') || before.includes('www.') || before.includes('@')) continue;
      const key = p.toLowerCase();
      if (!seen.has(key)) {
        seen.add(key);
        out.push({ path: p, relPath: p, name: p.split(/[\\/]/).pop() || p, size: 0 });
      }
    }
  }
  return out.sort((a, b) => (isMarkdownPath(a.name) ? 0 : 1) - (isMarkdownPath(b.name) ? 0 : 1) || a.path.localeCompare(b.path)).slice(0, 24);
}

export function normalizeBrowserUrl(raw) {
  const s = String(raw || '').trim();
  if (!s) return '';
  if (/^\/(?:app|api)\//i.test(s)) return s;
  if (/^https?:\/\//i.test(s)) return s;
  if (/^(?:localhost|127\.0\.0\.1|\d+\.\d+\.\d+\.\d+)(?::\d+)?(?:\/|$)/i.test(s)) return `http://${s}`;
  return `https://${s}`;
}

export function sortProjectFiles(rawList = []) {
  const items = (Array.isArray(rawList) ? rawList : [])
    .map(item => {
      if (typeof item === 'string') {
        const clean = item.trim();
        return clean ? { path: clean, relPath: clean, name: clean.split(/[\\/]/).pop() || clean, size: 0 } : null;
      }
      if (!item || typeof item !== 'object' || item.is_dir || item.type === 'dir') return null;
      const p = String(item.path || item.full_path || item.rel_path || item.name || '').trim();
      if (!p) return null;
      const rel = String(item.relPath || item.rel_path || item.relative_path || item.name || p).trim();
      const name = String(item.name || rel.split(/[\\/]/).pop() || p).trim();
      return { path: p, relPath: rel, name, size: Number(item.size || 0) };
    })
    .filter(Boolean);
  return items.sort((a, b) => {
    const am = isMarkdownPath(a.name || a.relPath) ? 0 : 1;
    const bm = isMarkdownPath(b.name || b.relPath) ? 0 : 1;
    if (am !== bm) return am - bm;
    return a.relPath.localeCompare(b.relPath);
  });
}

export function buildProjectFileTree(files = []) {
  const sorted = sortProjectFiles(files);
  const mkNode = (name, dirPath) => ({ name, path: dirPath, dirs: [], files: [], fileCount: 0, _dirMap: new Map() });
  const root = mkNode('', '');
  for (const f of sorted) {
    const norm = String(f.relPath || f.name || f.path || '').replace(/\\/g, '/').replace(/^(?:\.\/|\/)+/, '');
    const parts = norm.split('/').filter(Boolean);
    if (!parts.length) continue;
    let cur = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const seg = parts[i], nextPath = cur.path ? `${cur.path}/${seg}` : seg;
      let child = cur._dirMap.get(seg);
      if (!child) { child = mkNode(seg, nextPath); cur._dirMap.set(seg, child); cur.dirs.push(child); }
      cur = child;
    }
    cur.files.push({ ...f, name: parts[parts.length - 1] || f.name, relPath: norm });
  }
  const finalize = node => {
    delete node._dirMap;
    node.dirs.sort((a, b) => a.name.localeCompare(b.name));
    node.files.sort((a, b) => {
      const am = isMarkdownPath(a.name) ? 0 : 1, bm = isMarkdownPath(b.name) ? 0 : 1;
      return am !== bm ? am - bm : a.name.localeCompare(b.name);
    });
    let count = node.files.length;
    for (const d of node.dirs) count += finalize(d);
    node.fileCount = count;
    return count;
  };
  finalize(root);
  return root;
}

export function normalizeProjectLinks(raw) {
  const saved = [], discovered = [];
  const seenSaved = new Set(), seenDisc = new Set();
  const pushItem = (list, seen, rawItem, isSaved) => {
    if (!rawItem) return;
    const obj = typeof rawItem === 'string' ? { url: rawItem } : rawItem;
    const url = String(obj.url || obj.href || '').trim();
    if (!url) return;
    const key = url.replace(/\/+$/, '').toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    let fallback = url.replace(/^https?:\/\/(?:www\.)?/i, '').replace(/\/$/, '');
    if (fallback.length > 34) fallback = `${fallback.slice(0, 31)}…`;
    list.push({
      id: obj.id || '',
      url,
      title: String(obj.title || obj.label || '').trim() || fallback,
      saved: isSaved,
    });
  };
  if (Array.isArray(raw?.saved)) for (const x of raw.saved) pushItem(saved, seenSaved, x, true);
  if (Array.isArray(raw?.discovered)) for (const x of raw.discovered) if (!seenSaved.has(String(x?.url || x || '').trim().replace(/\/+$/, '').toLowerCase())) pushItem(discovered, seenDisc, x, false);
  const flat = Array.isArray(raw) ? raw : (Array.isArray(raw?.links) ? raw.links : []);
  for (const x of flat) {
    const isSaved = x?.saved === true || x?.pinned === true || x?.source === 'saved' || x?.kind === 'saved';
    if (isSaved) pushItem(saved, seenSaved, x, true);
    else if (!seenSaved.has(String(x?.url || x || '').trim().replace(/\/+$/, '').toLowerCase())) pushItem(discovered, seenDisc, x, false);
  }
  return { saved, discovered };
}

export function formatPickedElementChip(raw = {}) {
  const el = raw?.element && typeof raw.element === 'object' ? raw.element : raw;
  const tag = String(el?.tag || el?.tagName || '').trim().toLowerCase();
  const id = String(el?.id || '').trim().replace(/^#/, '');
  const clsArr = Array.isArray(el?.classes)
    ? el.classes
    : String(el?.className || el?.classes || '').trim().split(/\s+/).filter(Boolean);
  const cls = clsArr.slice(0, 2).map(c => c.replace(/^\./, '')).filter(Boolean);
  if (tag) return `<${tag}${id ? `#${id}` : ''}${cls.length ? `.${cls.join('.')}` : ''}>`;
  const sel = String(el?.selector || '').trim();
  return sel ? `<${sel.slice(0, 36)}>` : '<element>';
}

export function formatPickedElementPrompt(el = {}) {
  const chip = el.chip || formatPickedElementChip(el);
  const selector = String(el.selector || '').trim();
  const url = String(el.url || '').trim();
  const text = String(el.text || '').replace(/\s+/g, ' ').trim().slice(0, 160);
  const meta = [selector ? `selector: \`${selector}\`` : '', url ? `url: ${url}` : ''].filter(Boolean).join(', ');
  return `> Selected element: \`${chip}\`${meta ? ` (${meta})` : ''}${text ? ` — “${text}”` : ''}`;
}

function renderSubagentsPane({ subagents = [], openSubId = '', openSubTranscript = null, now = Date.now(), esc }) {
  if (openSubId) {
    const cur = subagents.find(s => matchSubagentRef(s, openSubId));
    const trSub = openSubTranscript?.subagent || null;
    const mergedSub = cur || trSub ? {
      ...(cur || {}),
      ...(trSub || {}),
      task_id: Number(trSub?.task_id || cur?.task_id || 0),
      needs_kind: trSub?.needs_kind || cur?.needs_kind || '',
      needs_is_error: Boolean(trSub?.needs_is_error || cur?.needs_is_error),
      why: trSub?.why || cur?.why || '',
      need: trSub?.need || cur?.need || '',
      human_required: Boolean(trSub?.human_required || cur?.human_required),
      status: trSub?.status || cur?.status || '',
    } : null;
    const name = openSubTranscript?.name || cur?.name || 'Subagent';
    const st = mergedSub ? (isSubWorking(mergedSub) ? 'Running' : (subNeedsLabel(mergedSub) || agoShort(now, mergedSub.updated) || 'Done')) : '';
    const subTaskId = Number(mergedSub?.task_id || 0);
    const whyTxt = String(mergedSub?.why || '').trim();
    const needTxt = String(mergedSub?.need || '').trim();
    const isPausedOrErr = Boolean(mergedSub && (mergedSub.status === 'needs' || isSubError(mergedSub)));
    const pauseSummaryHtml = (isPausedOrErr && (whyTxt || needTxt))
      ? `<div class="v5-sub-pause">${needTxt ? `<div class="v5-sub-pause-need">${esc(needTxt)}</div>` : ''}${whyTxt && whyTxt !== needTxt ? `<div class="v5-meta" style="white-space:normal;margin-top:4px">${esc(whyTxt)}</div>` : ''}</div>`
      : '';
    const subActionsHtml = subTaskId > 0
      ? `<div class="v5-sub-actions"><form id="v5-sub-reply-form" class="v5-sub-reply-form" data-v5-sub-task-id="${subTaskId}"><input id="v5-sub-reply-inp" class="v5-in" type="text" placeholder="Reply to subagent…" aria-label="Reply to subagent" autocomplete="off"><button type="submit" class="v5-pbtn" data-primary="1">Send reply</button></form><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-sub-retry="${subTaskId}">Retry subagent</button><button type="button" class="v5-qbtn" data-v5-sub-dismiss="${subTaskId}">Dismiss</button></div></div>`
      : '';
    const body = openSubTranscript?.loading
      ? '<div class="v5-rp-empty">Loading subagent transcript…</div>'
      : (openSubTranscript?.html || '<div class="v5-rp-empty">No recorded messages for this subagent yet.</div>');
    return `<div class="v5-rp-subhead v5-rp-subhead-detail"><div class="v5-rp-subnav"><button type="button" class="v5-qbtn" data-v5-sub-back="1">← Subagents</button><button type="button" class="v5-qbtn" data-v5-sub-refresh="1">Refresh</button></div><div class="v5-rp-submeta"><span class="v5-rp-stitle" title="${esc(cleanLabel(name))}">${esc(cleanLabel(name))}</span>${st ? `<span class="v5-meta">${esc(st)}</span>` : ''}</div></div>${pauseSummaryHtml}<div class="v5-rp-scroll"><div class="v5-rp-pad v5-logs-wrap">${body}</div></div>${subActionsHtml}`;
  }
  if (!subagents.length) return '<div class="v5-rp-scroll"><div class="v5-rp-empty">No subagents for this session yet.</div></div>';
  const isPausedSub = s => Boolean(s && (s.status === 'needs' || isSubError(s)) && Number(s.task_id) > 0);
  const pausedSubs = subagents.filter(isPausedSub);
  const bulkBar = pausedSubs.length > 0
    ? `<div class="v5-rp-subhead"><span class="v5-meta">${pausedSubs.length} paused</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-sub-resume-all="1">Resume paused (${pausedSubs.length})</button><button type="button" class="v5-qbtn" data-v5-sub-dismiss-all="1">Dismiss paused</button></div></div>`
    : '';
  const rows = subagents.map(s => {
    const meta = [s.model, s.effort].map(x => String(x || '').trim()).filter(Boolean).join(', ');
    const isWork = isSubWorking(s);
    const isErr = isSubError(s);
    const isOwnerWait = isSubOwnerWaiting(s);
    const isOtherPause = !isErr && !isOwnerWait && s?.status === 'needs';
    const needsLbl = subNeedsLabel(s);
    const stHtml = isWork
      ? '<span class="v5-meta">Running</span>'
      : (isErr ? `<span class="v5-exc alert">${esc(needsLbl || 'Error')}</span>`
        : (isOwnerWait ? `<span class="v5-exc">${esc(needsLbl || 'Waiting on you')}</span>`
          : (isOtherPause ? `<span class="v5-meta">${esc(needsLbl || 'Waiting')}</span>`
            : `<span class="v5-meta">${esc(agoShort(now, s.updated) || 'Done')}</span>`)));
    const lead = statusIconHtml(isWork ? 'running' : (isErr ? 'error' : (isOwnerWait ? 'waiting' : (isOtherPause ? 'dependency' : 'readDone'))));
    const tip = [s.name || 'Subagent', s.activity || s.summary || s.prompt || ''].filter(Boolean).join(' — ');
    if (isPausedSub(s)) {
      const subTid = Number(s.task_id);
      return `<div class="v5-srow v5-sub-row" title="${esc(tip)}"><button type="button" class="v5-sub-main" data-v5-sub-id="${esc(s.id)}">${lead}<span class="v5-trunc">${esc(cleanLabel(s.name || 'Subagent'))}</span>${stHtml}</button><div class="v5-acts v5-sub-inline-acts" style="flex:none"><button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-retry="${subTid}">Resume</button><button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-dismiss="${subTid}">Dismiss</button></div></div>`;
    }
    return `<button type="button" class="v5-srow" data-v5-sub-id="${esc(s.id)}" title="${esc(tip)}">${lead}<span class="v5-trunc">${esc(cleanLabel(s.name || 'Subagent'))}</span><span class="v5-acts v5-sub-row-meta" style="flex:0 1 auto;min-width:0;flex-wrap:nowrap">${meta ? `<span class="v5-meta v5-trunc">${esc(meta)}</span>` : ''}${stHtml}<span class="v5-chev">${CHEV}</span></span></button>`;
  }).join('');
  return `${bulkBar}<div class="v5-rp-scroll"><div class="v5-rp-list">${rows}</div></div>`;
}

function renderCodeLinesHtml(text, cleanPath, findQuery, esc) {
  const lines = String(text || '').split('\n');
  const q = String(findQuery || '').trim().toLowerCase();
  const capped = lines.slice(0, 1200);
  const rows = capped.map((line, idx) => {
    const ln = idx + 1;
    const hit = q && line.toLowerCase().includes(q);
    const snip = line.trim().slice(0, 140);
    return `<div class="v5-code-line${hit ? ' is-match' : ''}"><span class="v5-code-ln">${ln}</span><code class="v5-code-txt">${esc(line || ' ')}</code><button type="button" class="v5-line-quote" data-v5-quote-path="${esc(cleanPath)}" data-v5-quote-line="${ln}" data-v5-quote-text="${esc(snip)}" title="Quote line into composer">Quote</button></div>`;
  }).join('');
  const tail = lines.length > capped.length ? `<div class="v5-rp-empty">Showing first ${capped.length} of ${lines.length} lines.</div>` : '';
  return `<div class="v5-code-lines">${rows}${tail}</div>`;
}

function renderFilesPane({ fileState = {}, projectFiles = [], mentionedFiles = [], filesLoading = false, filesError = '', fileFilter = '', fileFindOpen = false, fileFindQuery = '', expandedDirs = null, projectSlug = '', renderMd, esc }) {
  const { path = '', loading = false, error = '', data = null, mode = 'rendered', copied = false } = fileState;
  if (path) {
    const cleanPath = String(data?.path || path).split('#')[0];
    const name = data?.name || cleanPath.split(/[\\/]/).filter(Boolean).pop() || 'File';
    const hasToggle = Boolean(data && (data.kind === 'markdown' || (data.kind === 'html' && typeof data.content === 'string')));
    const canFind = Boolean(data && ['markdown', 'code', 'text'].includes(data.kind) && typeof data.content === 'string' && data.content.length > 0);
    const srcLbl = data?.source === 'mac' ? 'Mac' : data?.source === 'windows' ? 'Windows' : (data?.source === 'vm' || data?.source === 'server' ? 'Cloud' : '');
    const dlHref = data?.raw_url ? `${data.raw_url}${String(data.raw_url).includes('?') ? '&' : '?'}download=1` : '';
    const toggleHtml = hasToggle
      ? `<div class="v5-tabs" role="group" aria-label="View mode"><button type="button" class="v5-tbtn${mode !== 'raw' ? ' on' : ''}" data-v5-file-mode="rendered">Rendered</button><button type="button" class="v5-tbtn${mode === 'raw' ? ' on' : ''}" data-v5-file-mode="raw">Raw</button></div>`
      : '';
    const findBtn = canFind ? `<button type="button" class="v5-qbtn v5-br-ibtn${fileFindOpen ? ' on' : ''}" data-v5-file-find-toggle="1" aria-label="Search in file" title="Search in file">${RP_IC.search}</button>` : '';
    const fq = String(fileFindQuery || '').trim().toLowerCase();
    const matchCount = canFind && fq ? String(data.content || '').split('\n').filter(l => l.toLowerCase().includes(fq)).length : 0;
    const findBar = canFind && fileFindOpen
      ? `<div class="v5-rp-find">${RP_IC.search}<input id="v5-file-find-inp" class="v5-in" type="search" value="${esc(fileFindQuery)}" placeholder="Search in file…" aria-label="Search in file">${fq ? `<span class="v5-meta">${matchCount} ${matchCount === 1 ? 'line' : 'lines'}</span>` : ''}</div>`
      : '';
    const metaBits = [
      `<span class="v5-rp-fpath" title="${esc(cleanPath)}">${esc(cleanPath)}</span>`,
      data && Number.isFinite(Number(data.size)) ? `<span class="v5-meta">${esc(fmtBytes(data.size))}</span>` : '',
      srcLbl ? `<span class="v5-meta">${esc(srcLbl)}</span>` : '',
      data?.truncated ? '<span class="v5-exc alert">Truncated</span>' : '',
    ].filter(Boolean).join('');
    let body = '';
    if (loading && !data) {
      body = '<div class="v5-rp-empty">Loading file…</div>';
    } else if (error) {
      body = `<div class="v5-rp-pad"><div class="fv-err"><div class="fv-err-msg">${esc(error)}</div><code class="fv-err-path">${esc(cleanPath)}</code><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button><button type="button" class="v5-qbtn" data-v5-file-browse="1">Browse project files</button></div></div></div>`;
    } else if (data) {
      const baseDir = cleanPath.startsWith('/') && !cleanPath.startsWith('/api/files/') && cleanPath.includes('/')
        ? (cleanPath.slice(0, cleanPath.lastIndexOf('/')) || '/')
        : '';
      if (data.kind === 'markdown') {
        body = (mode === 'raw' || fq)
          ? renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc)
          : `<div class="v5-rp-pad fv-md">${renderMd ? renderMd(data.content || '', esc, { baseDir, project: projectSlug }) : renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc)}</div>`;
      } else if (data.kind === 'code' || data.kind === 'text') {
        body = renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc);
      } else if (data.kind === 'image' && data.raw_url) {
        body = `<div class="v5-rp-pad"><button type="button" class="ev-shot" data-v5-file-lightbox="1" style="display:inline-flex;flex-direction:column;align-items:flex-start;max-width:100%"><img src="${esc(data.raw_url)}" alt="${esc(name)}" style="width:auto;height:auto;max-width:100%;max-height:480px;object-fit:contain;align-self:flex-start;background:var(--bg)"><span>${esc(name)}</span></button></div>`;
      } else if (data.kind === 'video' && data.raw_url) {
        body = `<div class="v5-rp-pad"><video class="v5-rp-video" controls playsinline preload="metadata" src="${esc(data.raw_url)}" style="width:100%;max-height:70vh;border-radius:10px;background:#090b10;display:block"></video></div>`;
      } else if (data.kind === 'audio' && data.raw_url) {
        body = `<div class="v5-rp-pad"><audio class="v5-rp-audio" controls preload="metadata" src="${esc(data.raw_url)}" style="width:100%"></audio></div>`;
      } else if (data.kind === 'pdf') {
        body = `<iframe class="v5-rp-frame" src="${esc(data.raw_url)}" title="${esc(name)}" allowfullscreen></iframe>`;
      } else if (data.kind === 'html') {
        body = mode === 'raw' && typeof data.content === 'string'
          ? renderCodeLinesHtml(data.content, cleanPath, fileFindQuery, esc)
          : `<iframe class="v5-rp-frame" sandbox="allow-scripts allow-popups" allow="fullscreen; autoplay" allowfullscreen src="${esc(data.raw_url)}" title="${esc(name)}"></iframe>`;
      } else {
        body = `<div class="v5-rp-empty"><p style="margin:0 0 10px">Binary file preview is not supported inline.</p>${dlHref ? `<a class="v5-pbtn" href="${esc(dlHref)}" download="${esc(name)}">Download file</a>` : ''}</div>`;
      }
    }
    const isFrame = Boolean(data && (data.kind === 'pdf' || (data.kind === 'html' && mode !== 'raw')));
    return `<div class="v5-rp-fhead"><div class="v5-flex-sb" style="gap:6px;flex-wrap:wrap"><div class="v5-acts" style="min-width:0;flex:1 1 160px;flex-wrap:nowrap"><button type="button" class="v5-qbtn" data-v5-file-browse="1" title="Browse project files">← Files</button><span class="v5-rp-stitle" title="${esc(name)}">${esc(name)}</span></div>${toggleHtml}</div><div class="v5-rp-fmeta">${metaBits}</div><div class="v5-acts">${findBtn}<button type="button" class="v5-qbtn" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button>${dlHref ? `<a class="v5-qbtn" href="${esc(dlHref)}" download="${esc(name)}">Download</a>` : ''}<button type="button" class="v5-qbtn" data-v5-file-browse="1">Project files</button></div></div>${findBar}<div class="v5-rp-scroll${isFrame ? ' is-frame' : ''}">${body}</div>`;
  }
  const sorted = sortProjectFiles(projectFiles);
  const q = String(fileFilter || '').trim().toLowerCase();
  const filtered = q ? sorted.filter(f => `${f.name} ${f.relPath}`.toLowerCase().includes(q)) : sorted;
  const filteredMent = q ? mentionedFiles.filter(f => `${f.name} ${f.relPath}`.toLowerCase().includes(q)) : mentionedFiles;
  const mentHtml = filteredMent.length
    ? `<div class="v5-rp-sec-hd"><span class="v5-meta">Mentioned in session</span><span class="v5-meta">${filteredMent.length}</span></div><div class="v5-rp-list">${filteredMent.map(f => `<button type="button" class="v5-srow v5-tree-file" data-v5-open-file="${esc(f.path)}" title="${esc(f.path)}">${isMarkdownPath(f.name) ? RP_IC.md : RP_IC.file}<span class="v5-trunc">${esc(f.name)}</span><span class="v5-chev">${CHEV}</span></button>`).join('')}</div>`
    : '';
  const tree = buildProjectFileTree(filtered);
  const forceExpand = Boolean(q), smartExpand = filtered.length <= 12, hasAnyDirs = tree.dirs.length > 0;
  const isDirOpen = dirPath => {
    if (forceExpand) return true;
    if (expandedDirs instanceof Map) return expandedDirs.has(dirPath) ? Boolean(expandedDirs.get(dirPath)) : smartExpand;
    if (expandedDirs instanceof Set) return expandedDirs.has(dirPath);
    if (Array.isArray(expandedDirs)) return expandedDirs.includes(dirPath);
    if (expandedDirs && typeof expandedDirs === 'object' && Object.prototype.hasOwnProperty.call(expandedDirs, dirPath)) return Boolean(expandedDirs[dirPath]);
    return smartExpand;
  };
  const MAX_ROWS = 300;
  const rowsArr = [];
  const walkTree = (node, depth) => {
    for (const dir of node.dirs) {
      if (rowsArr.length >= MAX_ROWS) return;
      const openDir = isDirOpen(dir.path), pad = 12 + depth * 14;
      rowsArr.push(`<button type="button" class="v5-srow v5-tree-dir${openDir ? ' is-open' : ''}" data-v5-dir-toggle="${esc(dir.path)}" aria-expanded="${openDir}" style="padding-left:${pad}px" title="${esc(dir.path)}"><span class="v5-tree-chev">${openDir ? RP_IC.chevDown : RP_IC.chevRight}</span>${RP_IC.folder}<span class="v5-trunc">${esc(dir.name)}</span><span class="v5-meta">${dir.fileCount}</span></button>`);
      if (openDir) walkTree(dir, depth + 1);
    }
    for (const f of node.files) {
      if (rowsArr.length >= MAX_ROWS) return;
      const fPad = 12 + depth * 14 + (hasAnyDirs ? 14 : 0);
      rowsArr.push(`<button type="button" class="v5-srow v5-tree-file" data-v5-open-file="${esc(f.path)}" style="padding-left:${fPad}px" title="${esc(f.relPath)}">${isMarkdownPath(f.name) ? RP_IC.md : RP_IC.file}<span class="v5-trunc">${esc(f.name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${f.size ? `<span class="v5-meta">${esc(fmtBytes(f.size))}</span>` : ''}<span class="v5-chev">${CHEV}</span></span></button>`);
    }
  };
  walkTree(tree, 0);
  const rows = rowsArr.join('');
  const treeHead = mentHtml && rows ? `<div class="v5-rp-sec-hd"><span class="v5-meta">Project files</span><span class="v5-meta">${filtered.length}</span></div>` : '';
  const listBody = filesLoading && !sorted.length && !mentHtml
    ? '<div class="v5-rp-empty">Loading project files…</div>'
    : (filesError && !sorted.length && !mentHtml ? `<div class="v5-rp-empty">${esc(filesError)}</div>` : ((mentHtml || rows) ? `${mentHtml}${treeHead}${rows ? `<div class="v5-rp-list v5-file-tree" role="tree" aria-label="Project files">${rows}</div>` : ''}` : `<div class="v5-rp-empty">${projectSlug ? 'No project files found.' : 'Select a project or click any file path in an outcome to open it here.'}</div>`));
  return `<div class="v5-rp-subhead"><input id="v5-files-q" class="v5-in" style="flex:1;height:30px" type="search" value="${esc(fileFilter)}" placeholder="Filter project files…" aria-label="Filter project files"><button type="button" class="v5-qbtn" data-v5-files-refresh="1">Refresh</button></div><div class="v5-rp-scroll">${listBody}</div>`;
}

function renderDiffLinesHtml(diffText, filePath, esc) {
  const lines = String(diffText || '').split('\n');
  let curLine = 0;
  const rows = lines.map(raw => {
    const hunk = raw.match(/^@@ -\d+(?:,\d+)? \+(\d+)/);
    if (hunk) {
      curLine = Number(hunk[1]) || 1;
      return `<div class="v5-diff-line v5-diff-hunk"><span class="v5-diff-ln"></span><code class="v5-code-txt">${esc(raw)}</code></div>`;
    }
    if (raw.startsWith('diff ') || raw.startsWith('index ') || raw.startsWith('---') || raw.startsWith('+++')) {
      return `<div class="v5-diff-line v5-diff-meta"><span class="v5-diff-ln"></span><code class="v5-code-txt">${esc(raw)}</code></div>`;
    }
    const isAdd = raw.startsWith('+'), isDel = raw.startsWith('-');
    const ln = isDel ? '' : (curLine > 0 ? curLine : '');
    if (!isDel && curLine > 0) curLine += 1;
    const cls = isAdd ? 'v5-diff-add' : (isDel ? 'v5-diff-del' : 'v5-diff-ctx');
    const snip = raw.slice(1).trim().slice(0, 140);
    const quoteBtn = (isAdd || isDel) ? `<button type="button" class="v5-line-quote" data-v5-quote-path="${esc(filePath)}" data-v5-quote-line="${ln || 1}" data-v5-quote-text="${esc(snip)}" title="Quote line into composer">Quote</button>` : '';
    return `<div class="v5-diff-line ${cls}"><span class="v5-diff-ln">${ln}</span><code class="v5-code-txt">${esc(raw || ' ')}</code>${quoteBtn}</div>`;
  }).join('');
  return `<div class="v5-diff-lines">${rows}</div>`;
}

function renderChangesPane({ changesState = {}, projectSlug = '', now = Date.now(), esc }) {
  const { loading = false, error = '', isGit = false, branch = '', files = [], selectedFile = '', diff = '', diffLoading = false } = changesState;
  if (selectedFile) {
    const name = selectedFile.split(/[\\/]/).pop() || selectedFile;
    const body = diffLoading
      ? '<div class="v5-rp-empty">Loading diff…</div>'
      : (diff ? renderDiffLinesHtml(diff, selectedFile, esc) : `<div class="v5-rp-empty">No diff available for ${esc(selectedFile)}.</div>`);
    return `<div class="v5-rp-subhead"><div class="v5-acts" style="min-width:0;flex:1"><button type="button" class="v5-qbtn" data-v5-changes-back="1">← Changes</button><span class="v5-rp-stitle" title="${esc(selectedFile)}">${esc(name)}</span></div><button type="button" class="v5-qbtn" data-v5-quote-path="${esc(selectedFile)}" data-v5-quote-line="0" data-v5-quote-text="">Quote file</button></div><div class="v5-rp-scroll">${body}</div>`;
  }
  const label = isGit ? (branch ? `Changes (${branch})` : 'Changes') : 'Recent files';
  const rows = (files || []).map(f => {
    const p = String(f.path || ''), name = p.split(/[\\/]/).pop() || p;
    const added = Number(f.added || 0), removed = Number(f.removed || 0);
    const metaHtml = isGit
      ? `${added > 0 ? `<span class="v5-diff-stat-add">+${added}</span>` : ''}${removed > 0 ? `<span class="v5-diff-stat-del">-${removed}</span>` : ''}${!added && !removed ? `<span class="v5-meta">${esc(f.status || 'modified')}</span>` : ''}`
      : (f.modified_ms ? `<span class="v5-meta">${esc(agoShort(now, f.modified_ms))}</span>` : '');
    return `<button type="button" class="v5-srow v5-tree-file" data-v5-change-file="${esc(p)}" data-v5-change-git="${isGit ? '1' : '0'}" title="${esc(p)}">${RP_IC.file}<span class="v5-trunc">${esc(name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${metaHtml}<span class="v5-chev">${CHEV}</span></span></button>`;
  }).join('');
  const body = !projectSlug
    ? '<div class="v5-rp-empty">Open a project to inspect modified files.</div>'
    : (loading && !files.length ? '<div class="v5-rp-empty">Checking changes…</div>'
      : (error && !files.length ? `<div class="v5-rp-empty">${esc(error)}</div>`
        : (rows ? `<div class="v5-rp-list">${rows}</div>` : `<div class="v5-rp-empty">${isGit ? 'Working tree clean.' : 'No recent file changes found.'}</div>`)));
  return `<div class="v5-rp-subhead"><span class="v5-meta">${esc(label)}</span><button type="button" class="v5-qbtn" data-v5-changes-refresh="1">Refresh</button></div><div class="v5-rp-scroll">${body}</div>`;
}

function renderBrowserPane({ browserState = {}, esc }) {
  const {
    url = '', draftUrl = '', pickMode = false,
    history = [], historyIdx = -1, reloadSeq = 0,
    links = { saved: [], discovered: [] }, linksLoading = false,
    consoleErrors = [],
  } = browserState;
  const canBack = historyIdx > 0, canFwd = historyIdx >= 0 && historyIdx < history.length - 1;
  const inputVal = draftUrl || url;
  const isSaved = url && (links.saved || []).some(l => l.url.replace(/\/+$/, '').toLowerCase() === url.replace(/\/+$/, '').toLowerCase());
  const errCount = Array.isArray(consoleErrors) ? consoleErrors.length : 0;
  const errBadge = errCount > 0
    ? `<button type="button" class="v5-qbtn v5-console-err-pill" data-v5-send-console-errors="1" title="Send captured console errors to composer">${RP_IC.alert}<span>Send ${errCount} ${errCount === 1 ? 'error' : 'errors'}</span></button>`
    : '';
  const statusRow = (pickMode || errBadge)
    ? `<div class="v5-br-mode-row">${pickMode ? '<span class="v5-meta" style="color:var(--honey)">Click an element on the page</span>' : '<span></span>'}${errBadge}</div>`
    : '';
  const openExt = url ? `<a class="v5-qbtn v5-br-ibtn" href="${esc(url)}" target="_blank" rel="noopener" aria-label="Open in new tab" title="Open in new tab">${RP_IC.ext}</a>` : '';
  const toolbar = `<div class="v5-br-bar"><div class="v5-br-nav"><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-back="1" ${canBack ? '' : 'disabled'} aria-label="Back" title="Back">${RP_IC.back}</button><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-fwd="1" ${canFwd ? '' : 'disabled'} aria-label="Forward" title="Forward">${RP_IC.fwd}</button><button type="button" class="v5-qbtn v5-br-ibtn" data-v5-browser-reload="1" ${url ? '' : 'disabled'} aria-label="Reload" title="Reload">${RP_IC.reload}</button><form id="v5-browser-form" class="v5-br-form"><input id="v5-browser-url" class="v5-in v5-br-url" type="text" value="${esc(inputVal)}" placeholder="Enter URL (https://…)" aria-label="Browser URL" autocomplete="off" spellcheck="false"></form><button type="button" class="v5-qbtn v5-br-ibtn${isSaved ? ' on' : ''}" data-v5-browser-save="1" ${url ? '' : 'disabled'} aria-label="Bookmark link" title="Bookmark link">${RP_IC.bookmark}</button><button type="button" class="v5-qbtn v5-br-ibtn${pickMode ? ' on' : ''}" data-v5-browser-pick="1" aria-pressed="${pickMode}" ${url ? '' : 'disabled'} aria-label="Pick element" title="${pickMode ? 'Cancel element picker' : 'Pick an element to attach to composer'}">${RP_IC.crosshair}</button>${openExt}</div>${statusRow}</div>`;

  const savedChips = (links.saved || []).map(l => `<span class="v5-br-chip on"><button type="button" data-v5-browser-open-url="${esc(l.url)}" title="${esc(l.url)}">${esc(l.title)}</button><button type="button" class="v5-br-chip-x" data-v5-browser-rm-link="${esc(l.url)}" data-v5-browser-rm-id="${esc(l.id)}" aria-label="Remove bookmark">×</button></span>`).join('');
  const discChips = (links.discovered || []).map(l => `<span class="v5-br-chip"><button type="button" data-v5-browser-open-url="${esc(l.url)}" title="${esc(l.url)}">${esc(l.title)}</button><button type="button" class="v5-br-chip-pin" data-v5-browser-pin-link="${esc(l.url)}" data-v5-browser-pin-title="${esc(l.title)}" title="Pin link">Pin</button></span>`).join('');
  const linksBar = (savedChips || discChips || linksLoading)
    ? `<div class="v5-br-links">${savedChips}${discChips}${linksLoading && !savedChips && !discChips ? '<span class="v5-meta">Loading links…</span>' : ''}</div>`
    : '';

  let viewHtml = '';
  if (!url) {
    viewHtml = '<div class="v5-rp-empty">Enter a URL above or open a saved project link.</div>';
  } else {
    const isInternal = /^\/(?:app|api)\//i.test(url);
    const frameSrc = isInternal
      ? `${url}${reloadSeq ? `${url.includes('?') ? '&' : '?'}_r=${reloadSeq}` : ''}`
      : `/api/browser/proxy?url=${encodeURIComponent(url)}${reloadSeq ? `&_r=${reloadSeq}` : ''}`;
    viewHtml = `<div class="v5-br-stage"><iframe id="v5-browser-frame" class="v5-br-frame" src="${esc(frameSrc)}" sandbox="allow-scripts allow-forms allow-same-origin allow-popups" allow="fullscreen; autoplay" allowfullscreen title="Browser"></iframe></div>`;
  }
  return `${toolbar}${linksBar}${viewHtml}`;
}

export function renderRightPanelHtml({
  open = false, tab = 'subagents', fullscreen = false, subagents = [], openSubId = '', openSubTranscript = null,
  fileState = {}, projectFiles = [], mentionedFiles = [], filesLoading = false, filesError = '', fileFilter = '', fileFindOpen = false, fileFindQuery = '', expandedDirs = null,
  changesState = {}, browserState = {}, projectSlug = '', now = Date.now(), renderMd = null, esc,
}) {
  if (!open) return '';
  const activeTab = ['subagents', 'files', 'changes', 'browser'].includes(tab) ? tab : 'subagents';
  const ownerWaitCount = subagents.filter(isSubOwnerWaiting).length;
  const tabs = [
    ['subagents', ownerWaitCount > 0 ? `Subagents (${ownerWaitCount} waiting)` : (subagents.length ? `Subagents (${subagents.length})` : 'Subagents')],
    ['files', 'Files'],
    ['changes', 'Changes'],
    ['browser', 'Browser'],
  ];
  const tabsHtml = `<div class="v5-tabs" role="tablist">${tabs.map(([id, lbl]) => `<button type="button" class="v5-tbtn${activeTab === id ? ' on' : ''}" data-v5-rptab="${id}" role="tab" aria-selected="${activeTab === id}">${esc(lbl)}</button>`).join('')}</div>`;
  let body = '';
  if (activeTab === 'subagents') body = renderSubagentsPane({ subagents, openSubId, openSubTranscript, now, esc });
  else if (activeTab === 'files') body = renderFilesPane({ fileState, projectFiles, mentionedFiles, filesLoading, filesError, fileFilter, fileFindOpen, fileFindQuery, expandedDirs, projectSlug, renderMd, esc });
  else if (activeTab === 'changes') body = renderChangesPane({ changesState, projectSlug, now, esc });
  else body = renderBrowserPane({ browserState, esc });
  const fullBtn = `<button type="button" class="v5-qbtn v5-rp-x${fullscreen ? ' on' : ''}" data-v5-rpanel-full="1" aria-pressed="${Boolean(fullscreen)}" aria-label="${fullscreen ? 'Exit full screen' : 'Expand panel to full screen'}" title="${fullscreen ? 'Exit full screen' : 'Expand panel to full screen'}">${fullscreen ? RP_IC.collapse : RP_IC.expand}</button>`;
  const panelCls = `v5-rpanel${fullscreen ? ' is-fullscreen v5-rp-full' : ''}`;
  return `<div class="v5-rp-scrim" data-v5-rpanel-close="backdrop"></div><aside id="v5-rpanel" class="${panelCls}" aria-label="Inspector panel"><div class="v5-rp-resizer" data-v5-rp-resizer="1" aria-hidden="true"></div><header class="v5-rp-head">${tabsHtml}<div class="v5-rp-hacts">${fullBtn}<button type="button" class="v5-qbtn v5-rp-x" data-v5-rpanel-close="btn" aria-label="Close panel" title="Close panel">${RP_IC.close}</button></div></header><div class="v5-rp-body">${body}</div></aside>`;
}

export function createRightPanelController({
  api, getProjectSlug, getBaseDir, getSessionTasks, openLightbox, onElementPicked, onQuote, onOpenInteractive, onRender, onToast,
}) {
  let open = readStoredRpOpen(), tab = readStoredRpTab(), fullscreen = false, width = readStoredRpWidth();
  const persistRpState = () => {
    try {
      globalThis.localStorage?.setItem?.(RP_OPEN_KEY, open ? '1' : '0');
      globalThis.localStorage?.setItem?.(RP_TAB_KEY, tab);
    } catch {}
  };
  let fileSeq = 0, copyTimer = 0;
  let lastFilesSlug = '', filesLoading = false, filesError = '', fileFilter = '', fileFindOpen = false, fileFindQuery = '';
  const filesCache = new Map(), dirStateBySlug = new Map();
  const fileState = { path: '', project: '', loading: false, error: '', data: null, mode: 'rendered', copied: false };

  let lastChangesSlug = '';
  const changesState = { loading: false, error: '', isGit: false, branch: '', files: [], selectedFile: '', diff: '', diffLoading: false };

  let lastLinksSlug = '', linksLoading = false;
  const linksCache = new Map();
  const browserState = {
    url: '', draftUrl: '', pickMode: false,
    history: [], historyIdx: -1, reloadSeq: 0,
    links: { saved: [], discovered: [] }, linksLoading: false,
    consoleErrors: [],
  };

  const currentSlug = () => String(getProjectSlug?.() || '').trim();
  const sendPickMessage = enabled => {
    try {
      const frame = globalThis.document?.getElementById?.('v5-browser-frame');
      frame?.contentWindow?.postMessage({ type: 'hive-browser-pick', enabled: Boolean(enabled) }, '*');
    } catch {}
  };

  const loadProjectFiles = (force = false) => {
    const slug = currentSlug();
    if (!slug) { lastFilesSlug = ''; filesLoading = false; filesError = ''; return; }
    if (!force && filesCache.has(slug) && lastFilesSlug === slug) return;
    lastFilesSlug = slug;
    filesLoading = true; filesError = '';
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/files`).then(r => {
      const list = Array.isArray(r) ? r : (Array.isArray(r?.files) ? r.files : []);
      filesCache.set(slug, sortProjectFiles(list));
      filesLoading = false; filesError = '';
      onRender?.(true);
    }).catch(e => {
      filesLoading = false;
      filesError = e?.message || 'Could not load project files.';
      onRender?.(true);
    });
  };

  const loadChanges = (force = false) => {
    const slug = currentSlug();
    if (!slug) { lastChangesSlug = ''; Object.assign(changesState, { loading: false, error: '', files: [], isGit: false, branch: '', selectedFile: '', diff: '' }); return; }
    if (!force && lastChangesSlug === slug && (changesState.files.length || changesState.loading)) return;
    lastChangesSlug = slug;
    changesState.loading = true; changesState.error = '';
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/changes`).then(r => {
      if (currentSlug() !== slug) return;
      changesState.loading = false;
      changesState.isGit = Boolean(r?.is_git);
      changesState.branch = String(r?.branch || '');
      changesState.files = Array.isArray(r?.files) ? r.files : [];
      onRender?.(true);
    }).catch(() => {
      if (currentSlug() !== slug) return;
      changesState.loading = false;
      changesState.error = 'Changes view unavailable right now.';
      onRender?.(true);
    });
  };

  const openChangeDiff = filePath => {
    const slug = currentSlug();
    if (!slug || !filePath) return;
    changesState.selectedFile = filePath;
    changesState.diff = '';
    changesState.diffLoading = true;
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/changes?file=${encodeURIComponent(filePath)}`).then(r => {
      if (changesState.selectedFile !== filePath) return;
      changesState.diffLoading = false;
      changesState.diff = String(r?.diff || '');
      onRender?.(true);
    }).catch(() => {
      if (changesState.selectedFile !== filePath) return;
      changesState.diffLoading = false;
      changesState.diff = '';
      onRender?.(true);
    });
  };

  const openFile = (rawPath, opts = {}) => {
    const clean = String(rawPath || '').trim();
    if (!clean) return;
    const seq = ++fileSeq;
    const project = String(opts?.project || currentSlug() || '').trim();
    const baseDir = String(opts?.baseDir || getBaseDir?.(project) || '').trim();
    open = true; tab = 'files'; fileFindOpen = false; fileFindQuery = '';
    persistRpState();
    Object.assign(fileState, { path: clean, project, loading: true, error: '', data: null, mode: 'rendered', copied: false });
    onRender?.(true);
    const qs = new URLSearchParams({ path: clean });
    if (project) qs.set('project', project);
    if (baseDir) qs.set('base_dir', baseDir);
    api(`/api/file-preview?${qs.toString()}`).then(data => {
      if (seq !== fileSeq) return;
      fileState.loading = false;
      fileState.data = data;
      fileState.path = data?.path || clean;
      onRender?.(true);
    }).catch(err => {
      if (seq !== fileSeq) return;
      fileState.loading = false;
      fileState.error = err?.message || 'File not found on Hive server or connected devices.';
      onRender?.(true);
    });
  };

  const loadBrowserLinks = (force = false) => {
    const slug = currentSlug();
    if (!slug) { browserState.links = { saved: [], discovered: [] }; browserState.linksLoading = false; lastLinksSlug = ''; return; }
    if (!force && linksCache.has(slug) && lastLinksSlug === slug) {
      browserState.links = linksCache.get(slug);
      return;
    }
    lastLinksSlug = slug;
    linksLoading = true; browserState.linksLoading = true;
    onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/links`).then(r => {
      const norm = normalizeProjectLinks(r);
      linksCache.set(slug, norm);
      if (currentSlug() === slug) browserState.links = norm;
      linksLoading = false; browserState.linksLoading = false;
      onRender?.(true);
    }).catch(() => {
      linksLoading = false; browserState.linksLoading = false;
      onRender?.(true);
    });
  };

  const navigateBrowser = (rawUrl, { pushHistory = true } = {}) => {
    const u = normalizeBrowserUrl(rawUrl);
    if (!u) return;
    browserState.url = u;
    browserState.draftUrl = u;
    browserState.pickMode = false;
    browserState.consoleErrors = [];
    if (pushHistory) {
      const trimmed = browserState.history.slice(0, browserState.historyIdx + 1);
      if (trimmed.at(-1) !== u) { trimmed.push(u); browserState.history = trimmed; browserState.historyIdx = trimmed.length - 1; }
    }
    onRender?.(true);
  };

  const setOpen = (nextOpen, nextTab = '') => {
    open = Boolean(nextOpen);
    if (!open) fullscreen = false;
    if (nextTab && RP_TABS.includes(nextTab)) tab = nextTab;
    persistRpState();
    if (open) {
      if (tab === 'files' && !fileState.path) loadProjectFiles(false);
      if (tab === 'changes') loadChanges(false);
      if (tab === 'browser') loadBrowserLinks(false);
    } else if (browserState.pickMode) {
      browserState.pickMode = false;
      sendPickMessage(false);
    }
    onRender?.(true);
  };

  const setFullscreen = next => {
    const val = Boolean(next);
    if (val && !open) return;
    if (fullscreen !== val) { fullscreen = val; onRender?.(true); }
  };

  const startResize = e => {
    if (!open || fullscreen || typeof window === 'undefined') return;
    e.preventDefault?.();
    const startX = Number(e.clientX || 0), startW = width;
    const onMove = mv => {
      const next = clampRpWidth(startW + (startX - Number(mv.clientX || 0)));
      if (next === width) return;
      width = next;
      const shell = globalThis.document?.querySelector?.('.v5-shell');
      if (shell?.style) shell.style.setProperty('--v5-rp-w', `${width}px`);
    };
    const onUp = () => {
      window.removeEventListener?.('pointermove', onMove);
      window.removeEventListener?.('pointerup', onUp);
      try { globalThis.localStorage?.setItem?.(RP_W_KEY, String(width)); } catch {}
    };
    window.addEventListener?.('pointermove', onMove);
    window.addEventListener?.('pointerup', onUp);
  };

  const recordConsoleError = msg => {
    const clean = String(msg || '').trim().slice(0, 240);
    if (!clean || browserState.consoleErrors.at(-1) === clean) return;
    browserState.consoleErrors = [...browserState.consoleErrors.slice(-29), clean];
    onRender?.(true);
  };

  const handleMessage = e => {
    const d = e?.data;
    if (!d || typeof d !== 'object') return;
    if (d.type === 'hive-console-error' || d.type === 'hive-browser-error') {
      recordConsoleError(d.message || d.error || '');
      return;
    }
    if (d.type === 'hive-element-picked') {
      const el = d.element && typeof d.element === 'object' ? d.element : d;
      const chip = formatPickedElementChip(el);
      const picked = {
        chip,
        selector: String(el.selector || '').trim(),
        tag: String(el.tag || el.tagName || '').trim().toLowerCase(),
        url: String(el.url || browserState.url || '').trim(),
        text: String(el.text || el.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 180),
      };
      browserState.pickMode = false;
      sendPickMessage(false);
      onElementPicked?.(picked);
      onRender?.(true);
    }
  };

  const handleClick = async e => {
    const b = e.target?.closest?.('[data-v5-rpanel-toggle],[data-v5-rpanel-full],[data-v5-rpanel-close],[data-v5-rptab],[data-v5-dir-toggle],[data-v5-file-browse],[data-v5-file-mode],[data-v5-file-copy],[data-v5-file-find-toggle],[data-v5-file-lightbox],[data-v5-open-file],[data-v5-files-refresh],[data-v5-changes-refresh],[data-v5-changes-back],[data-v5-change-file],[data-v5-quote-path],[data-v5-send-console-errors],[data-v5-browser-back],[data-v5-browser-fwd],[data-v5-browser-reload],[data-v5-browser-save],[data-v5-browser-pick],[data-v5-browser-open-url],[data-v5-browser-pin-link],[data-v5-browser-rm-link]');
    if (!b) return false;
    const d = b.dataset;
    if (d.v5RpanelToggle) { setOpen(!open); return true; }
    if (d.v5RpanelFull) { setFullscreen(!fullscreen); return true; }
    if (d.v5RpanelClose) {
      if (d.v5RpanelClose === 'backdrop' && e.target !== b) return true;
      setOpen(false); return true;
    }
    if (d.v5Rptab) { setOpen(true, d.v5Rptab); return true; }
    if (d.v5DirToggle !== undefined) {
      const slug = currentSlug(), dirPath = d.v5DirToggle;
      if (!dirStateBySlug.has(slug)) dirStateBySlug.set(slug, new Map());
      const dm = dirStateBySlug.get(slug), total = (filesCache.get(slug) || []).length;
      const cur = dm.has(dirPath) ? dm.get(dirPath) : (total <= 12);
      dm.set(dirPath, !cur);
      onRender?.(true);
      return true;
    }
    if (d.v5FileBrowse) { fileState.path = ''; fileState.data = null; fileState.error = ''; fileFindOpen = false; fileFindQuery = ''; loadProjectFiles(false); onRender?.(true); return true; }
    if (d.v5FileMode) { fileState.mode = d.v5FileMode === 'raw' ? 'raw' : 'rendered'; onRender?.(true); return true; }
    if (d.v5FileFindToggle) { fileFindOpen = !fileFindOpen; if (!fileFindOpen) fileFindQuery = ''; onRender?.(true); return true; }
    if (d.v5FileCopy) {
      const val = fileState.data?.path || fileState.path;
      if (val) globalThis.navigator?.clipboard?.writeText?.(val)?.catch?.(() => {});
      fileState.copied = true; onRender?.(true);
      clearTimeout(copyTimer);
      copyTimer = setTimeout(() => { fileState.copied = false; onRender?.(true); }, 1400);
      return true;
    }
    if (d.v5FileLightbox && fileState.data?.raw_url) { openLightbox?.(fileState.data.raw_url, fileState.data.name || 'Image'); return true; }
    if (d.v5OpenFile) { onOpenInteractive?.(); openFile(d.v5OpenFile); return true; }
    if (d.v5FilesRefresh) { loadProjectFiles(true); return true; }
    if (d.v5ChangesRefresh) { loadChanges(true); return true; }
    if (d.v5ChangesBack) { changesState.selectedFile = ''; changesState.diff = ''; onRender?.(true); return true; }
    if (d.v5ChangeFile) {
      if (d.v5ChangeGit === '1') openChangeDiff(d.v5ChangeFile);
      else openFile(d.v5ChangeFile);
      return true;
    }
    if (d.v5QuotePath) {
      const ln = Number(d.v5QuoteLine || 0), txt = String(d.v5QuoteText || '').trim();
      const snippet = ln > 0 ? `> \`${d.v5QuotePath}:${ln}\`${txt ? ` ${txt}` : ''}` : `> \`${d.v5QuotePath}\``;
      if (!onQuote?.(snippet)) globalThis.navigator?.clipboard?.writeText?.(snippet)?.catch?.(() => {});
      return true;
    }
    if (d.v5SendConsoleErrors) {
      const errs = browserState.consoleErrors;
      if (!errs.length) return true;
      const src = browserState.url || 'browser preview';
      const snippet = `> Console errors from \`${src}\`\n${errs.slice(0, 12).map(x => `- ${x}`).join('\n')}`;
      browserState.consoleErrors = [];
      if (!onQuote?.(snippet)) globalThis.navigator?.clipboard?.writeText?.(snippet)?.catch?.(() => {});
      onRender?.(true);
      return true;
    }
    if (d.v5BrowserBack && browserState.historyIdx > 0) { browserState.historyIdx -= 1; navigateBrowser(browserState.history[browserState.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserFwd && browserState.historyIdx < browserState.history.length - 1) { browserState.historyIdx += 1; navigateBrowser(browserState.history[browserState.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserReload && browserState.url) {
      browserState.consoleErrors = [];
      browserState.reloadSeq += 1;
      onRender?.(true);
      return true;
    }
    if (d.v5BrowserPick && browserState.url) {
      browserState.pickMode = !browserState.pickMode;
      sendPickMessage(browserState.pickMode);
      onRender?.(true);
      return true;
    }
    if (d.v5BrowserOpenUrl) { onOpenInteractive?.(); setOpen(true, 'browser'); navigateBrowser(d.v5BrowserOpenUrl); return true; }
    if (d.v5BrowserSave || d.v5BrowserPinLink) {
      const slug = currentSlug(), targetUrl = d.v5BrowserPinLink || browserState.url;
      if (!slug || !targetUrl) return true;
      try {
        await api(`/api/projects/${encodeURIComponent(slug)}/links`, { url: targetUrl, title: d.v5BrowserPinTitle || '' }, 'POST');
        loadBrowserLinks(true);
      } catch (err) { onToast?.({ title: 'Could not save link', detail: err?.message || 'Request failed' }); }
      return true;
    }
    if (d.v5BrowserRmLink) {
      const slug = currentSlug(), lid = String(d.v5BrowserRmId || '').trim();
      if (!slug) return true;
      try {
        if (lid) await api(`/api/projects/${encodeURIComponent(slug)}/links/${encodeURIComponent(lid)}`, undefined, 'DELETE');
        else await api(`/api/projects/${encodeURIComponent(slug)}/links`, { url: d.v5BrowserRmLink }, 'DELETE');
        loadBrowserLinks(true);
      } catch (err) { onToast?.({ title: 'Could not remove link', detail: err?.message || 'Request failed' }); }
      return true;
    }
    return false;
  };

  const handleInput = e => {
    if (e.target?.id === 'v5-files-q') { fileFilter = e.target.value; onRender?.(true); return true; }
    if (e.target?.id === 'v5-file-find-inp') { fileFindQuery = e.target.value; onRender?.(true); return true; }
    if (e.target?.id === 'v5-browser-url') { browserState.draftUrl = e.target.value; return true; }
    return false;
  };

  const handleSubmit = e => {
    if (e.target?.id === 'v5-browser-form') {
      e.preventDefault();
      const inp = e.target.querySelector?.('#v5-browser-url');
      navigateBrowser(inp?.value || browserState.draftUrl);
      return true;
    }
    return false;
  };

  const syncProject = slug => {
    const s = String(slug || '').trim();
    if (!open || !s) return;
    if (tab === 'files' && !fileState.path && lastFilesSlug !== s) loadProjectFiles(false);
    if (tab === 'changes' && lastChangesSlug !== s) { changesState.selectedFile = ''; changesState.diff = ''; loadChanges(true); }
    if (tab === 'browser' && lastLinksSlug !== s) loadBrowserLinks(false);
  };

  return {
    isOpen: () => open,
    isFullscreen: () => fullscreen,
    getTab: () => tab,
    getWidth: () => width,
    setOpen,
    setFullscreen,
    startResize,
    openFile,
    navigateBrowser,
    syncProject,
    handleClick,
    handleInput,
    handleSubmit,
    handleMessage,
    getRenderProps: () => {
      const slug = currentSlug();
      return {
        open,
        tab,
        fullscreen,
        width,
        fileState: { ...fileState },
        projectFiles: filesCache.get(slug) || [],
        mentionedFiles: extractSessionMentionedFiles(getSessionTasks?.() || []),
        filesLoading,
        filesError,
        fileFilter,
        fileFindOpen,
        fileFindQuery,
        expandedDirs: dirStateBySlug.get(slug) || new Map(),
        changesState: { ...changesState },
        browserState: { ...browserState, links: linksCache.get(slug) || browserState.links },
        projectSlug: slug,
      };
    },
  };
}
