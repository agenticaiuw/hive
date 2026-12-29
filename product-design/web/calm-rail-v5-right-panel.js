// Unified right-side inspector panel + shell renderer for Hive Web/Mobile: Dynamic Tabs & Flat Obsidian UI.
import { isNeedsError, isPanelTaskUnread } from './chat.js';
import { cleanLabel, prettySlug, projectDisplayLabel, isNamedProject, sessionGroupKey, sortSessionSubagents, matchSubagentRef, canonicalProjectSlug, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents, groupProjectAgents, deriveProjectLead, isBg, isSub, isSubWorking, isSubError, isSubOwnerWaiting, subNeedsLabel, isTaskOwnerWaiting, isUnblockedOwnerTask, sessionTransferMeta, sessionRuntimeStatus, hasStructuredReviewFields, resolveReviewFields, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, buildStructuredReviewPayload, statusIconHtml, taskStatusIconHtml, formatTaskDurationCompact, agentStatusIconHtml, filterVisibleSessionTasks, isTaskDone, isTaskUnreadDone, isTaskInProgress, isTaskNotStarted, isSubagentBackedWorking, waitingBlockerLabel, sortDoneTasks, groupFollowUpThreads, buildTaskFilterTabs, effectiveTaskFilter, countTaskFilterBuckets, matchesTaskFilter, countAgentFilterBuckets, matchesAgentFilter, taskFilterEmptyText, renderUnreadStepperHtml, fileTypeIconSvg } from './calm-rail-v5-model.js';
import { renderInlineComposerHtml } from './composer-inline.js';
import { createDynamicTabsState, renderDynamicRpTabBarHtml } from './calm-rail-v5-tabs.js';
import { renderPromptTimelineHtml } from './calm-rail-v5-timeline.js';
import { parseFileLineTarget, renderAnsiAndFileLinksHtml, renderBreadcrumbsHtml } from './trace-craft.js';

const CHECK_SVG = `<svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="20 6 9 17 4 12"/></svg>`;
const srDrafts = new Map(), srSubmitted = new Map(), srErrShown = new Set(), srBusy = new Set(), srDetached = new Set(), srKey = (tid, cid) => `${+tid || 0}:${cid || ''}`;
export const getStructuredDraft = (tid, clarify) => ({ ...defaultStructuredAnswers(clarify?.fields || []), ...(srDrafts.get(srKey(tid, clarify?.id)) || {}) });
export const isStructuredDetached = (tid, cid = '') => srDetached.has(srKey(tid, cid));
export const setStructuredDetached = (tid, cid = '', detached = true) => { const k = srKey(tid, cid); if (detached) srDetached.add(k); else srDetached.delete(k); };
export function getStructuredSelectionSummary(tid, clarify) {
  if (!hasStructuredReviewFields(clarify)) return null;
  const cid = String(clarify?.id || ''), key = srKey(tid, cid);
  if (srSubmitted.has(key) || srDetached.has(key)) return null;
  const cur = getStructuredDraft(tid, clarify), entries = resolveReviewFields(clarify.fields, cur), { valid, missing } = validateStructuredReview(clarify.fields, cur), mod = isStructuredReviewModified(clarify.fields, cur);
  const count = entries.filter(({ f, val }) => (f.kind === 'toggle' || f.kind === 'confirm') ? Boolean(val) : (f.kind === 'multi' ? val.length > 0 : String(val ?? '').trim().length > 0)).length || entries.length;
  const label = `✓ ${count} ${count === 1 ? 'choice' : 'choices'} selected`;
  const hint = valid ? (mod ? 'Press Send to submit choices, or add a note' : 'Press Send to submit, or × to ask a plain follow-up') : `${missing.length} required ${missing.length === 1 ? 'field' : 'fields'} remaining`;
  return { tid: +tid || 0, cid, count, label, hint, valid, missing, modified: mod, busy: srBusy.has(key) };
}
export function structuredReviewHtml({ task, clarify, values = null, submitted = null, submitting = false, showValidation = false, esc }) {
  if (!hasStructuredReviewFields(clarify)) return '';
  const tid = +(task?.id || clarify?.task_id || 0), cid = String(clarify?.id || ''), key = srKey(tid, cid), cur = values || getStructuredDraft(tid, clarify), subTxt = submitted ?? srSubmitted.get(key) ?? null, showErr = showValidation || srErrShown.has(key);
  if (subTxt) return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Submitted review"><div class="v5-pad v5-col" style="gap:8px"><div style="display:flex;align-items:center;gap:8px;font-weight:500;color:var(--good)">${CHECK_SVG}<span>Response sent</span></div><div class="v5-muted" style="white-space:pre-wrap">${esc(subTxt)}</div></div></section>`;
  const entries = resolveReviewFields(clarify.fields, cur), { missing } = validateStructuredReview(clarify.fields, cur), missIds = new Set(missing.map(m => m.id)), mod = isStructuredReviewModified(clarify.fields, cur), q = String(clarify.question || task?.need || 'Review details before proceeding').trim(), why = String(clarify.why || '').trim(), safe = v => JSON.stringify(v).replace(/"/g, '&quot;'), tip = h => h ? ` title="${esc(h)}"` : '';
  const rows = entries.map(({ f, val }) => {
    const err = showErr && missIds.has(f.id) ? '<div class="sr-error">Required before sending.</div>' : '';
    if (f.kind === 'choice' || f.kind === 'multi') { const sel = f.kind === 'multi' ? new Set(val) : null; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><span class="v5-meta"${tip(f.hint)}>${esc(f.label)}</span><div class="sr-choices" role="${f.kind === 'multi' ? 'group' : 'radiogroup'}" aria-label="${esc(f.label)}">${f.options.map(o => `<button type="button" class="sr-opt" data-sr-choice="${esc(f.id)}" aria-pressed="${f.kind === 'multi' ? (sel.has(o.value) || sel.has(o.label)) : (val === o.value || val === o.label)}"${tip(o.detail || f.hint)} onclick="window.${f.kind === 'multi' ? '__hiveSrMulti' : '__hiveSrSet'}?.(${tid},${safe(cid)},${safe(f.id)},${safe(o.value)})">${esc(o.label)}</button>`).join('')}</div>${err}</div>`; }
    if (f.kind === 'toggle' || f.kind === 'confirm') { const tg = f.kind === 'toggle'; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><button type="button" class="${tg ? 'sr-trow' : 'sr-crow'}" role="${tg ? 'switch' : 'checkbox'}" aria-checked="${val}"${tip(f.hint)} onclick="window.__hiveSrSet?.(${tid},${safe(cid)},${safe(f.id)},${!val})">${tg ? `<span>${esc(f.label)}</span><span class="sr-sw" aria-hidden="true"></span>` : `<span class="sr-cbox" aria-hidden="true">${CHECK_SVG}</span><span>${esc(f.label)}</span>`}</button>${err}</div>`; }
    const fid = `sr-inp-${tid}-${f.id.replace(/[^a-zA-Z0-9_-]/g, '_')}`, ph = f.placeholder || f.hint || '', ext = f.url ? `<a class="v5-link" href="${esc(f.url)}" target="_blank" rel="noopener">${esc(f.urlLabel)} ↗</a>` : '';
    const ctrl = f.multiline ? `<textarea id="${fid}" class="sr-textarea${err ? ' invalid' : ''}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">${esc(val)}</textarea>` : `<input id="${fid}" type="text" class="sr-input${f.mono ? ' mono' : ''}${err ? ' invalid' : ''}" value="${esc(val)}" placeholder="${esc(ph)}"${tip(f.hint)} oninput="window.__hiveSrInput?.(${tid},${safe(cid)},${safe(f.id)},this.value)">`;
    return `<div class="sr-field" data-sr-field="${esc(f.id)}"><div class="v5-flex-sb"><label class="v5-meta" for="${fid}"${tip(f.hint)}>${esc(f.label)}</label>${ext}</div>${ctrl}${err}</div>`;
  }).join('');
  const resetHtml = mod ? `<button type="button" class="v5-link" style="background:transparent;border:0;padding:0;cursor:pointer;color:var(--muted)" onclick="window.__hiveSrReset?.(${tid},${safe(cid)})">Reset defaults</button>` : '';
  return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Structured review"><div class="sr-head v5-flex-sb"><div><h3 class="v5-h2">${esc(q)}</h3>${why && why.toLowerCase() !== q.toLowerCase() ? `<p class="v5-muted" style="margin:6px 0 0">${esc(why)}</p>` : ''}</div>${resetHtml}</div><div class="v5-col" style="gap:0">${rows}</div></section>`;
}
export function bindStructuredReviewHandlers({ api, getClarify, onSubmitted, note, rerender }) {
  if (typeof globalThis === 'undefined') return;
  const setD = (tid, cid, fn) => { const k = srKey(tid, cid), c = getClarify(tid), nxt = fn(getStructuredDraft(tid, c), c); srDrafts.set(k, nxt); srDetached.delete(k); return { k, c, nxt }; };
  Object.assign(globalThis, {
    __hiveSrSet: (tid, cid, fid, val) => { setD(tid, cid, cur => ({ ...cur, [fid]: val })); rerender(); },
    __hiveSrMulti: (tid, cid, fid, val) => { setD(tid, cid, cur => { const a = Array.isArray(cur[fid]) ? [...cur[fid]] : []; return { ...cur, [fid]: a.includes(val) ? a.filter(x => x !== val) : [...a, val] }; }); rerender(); },
    __hiveSrInput: (tid, cid, fid, val) => { setD(tid, cid, cur => ({ ...cur, [fid]: val })); },
    __hiveSrReset: (tid, cid) => { const k = srKey(tid, cid); srDrafts.delete(k); srErrShown.delete(k); srDetached.delete(k); rerender(); },
    __hiveSrSubmit: async (tid, cid, extraNote = '') => { const c = getClarify(tid), k = srKey(tid, cid); if (!hasStructuredReviewFields(c) || srBusy.has(k)) return false; const vals = getStructuredDraft(tid, c), chk = validateStructuredReview(c.fields, vals); if (!chk.valid) { srErrShown.add(k); rerender(); globalThis.document?.querySelector?.(`[data-sr-field="${chk.missing[0]?.id}"] input,[data-sr-field="${chk.missing[0]?.id}"] textarea`)?.focus?.(); return false; } const payload = buildStructuredReviewPayload(c.fields, vals), cleanNote = String(extraNote || '').trim(); const fullAnswer = cleanNote ? `${payload.answer}\nNote: ${cleanNote}` : payload.answer; srBusy.add(k); rerender(); try { await api(`/api/tasks/${+tid}/clarify`, { ...payload, answer: fullAnswer, choice: fullAnswer, ...(cleanNote ? { note: cleanNote } : {}) }, 'POST', { idempotent: true }); srSubmitted.set(k, fullAnswer); srDrafts.delete(k); srErrShown.delete(k); srDetached.delete(k); onSubmitted?.(+tid, { ...payload, answer: fullAnswer, note: cleanNote }); return true; } catch (e) { note?.(e.message || 'Could not send response.'); return false; } finally { srBusy.delete(k); rerender(); } },
  });
}

export function renderContextMenuHtml(ctx) {
  if (!ctx) return '';
  const x = Math.max(8, Math.round(Number(ctx.x) || 12)), y = Math.max(8, Math.round(Number(ctx.y) || 12));
  if (ctx.kind === 'task') {
    const isUnread = Boolean(ctx.unread);
    return `<div class="v5-ctx-scrim" data-v5-ctx-close="backdrop"></div><div id="v5-ctx-menu" class="v5-ctx-menu" role="menu" aria-label="Task actions" style="left:${x}px;top:${y}px"><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="toggle-task-read">${isUnread ? 'Mark read' : 'Mark unread'}</button></div>`;
  }
  if (ctx.kind === 'runtime') {
    const safeLbl = String(ctx.runtimeLabel || 'Runtime').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
    const txItem = ctx.transferId ? `<button type="button" class="v5-ctx-item" role="menuitem" data-v5-transfer="${Number(ctx.transferId)}" data-v5-target="hive">Transfer to Hive</button><div class="v5-ctx-sep"></div>` : '';
    const hasT = Number(ctx.taskId || 0) > 0;
    return `<div class="v5-ctx-scrim" data-v5-ctx-close="backdrop"></div><div id="v5-ctx-menu" class="v5-ctx-menu" role="menu" aria-label="Runtime actions" style="left:${x}px;top:${y}px"><div class="v5-rgrp-hd">${safeLbl}</div>${txItem}${hasT ? '<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-mac">Run Local on Mac</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-vm">Hand off to Cloud VM</button>' : ''}</div>`;
  }
  const canPause = ctx.status === 'working' || ctx.status === 'open';
  const hasTask = Number(ctx.taskId || 0) > 0;
  const isProj = ctx.kind === 'project';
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
    detailHtml = `<div class="v5-grid3" style="margin-bottom:20px"><div class="v5-card v5-pad"><div class="v5-meta">Pending events</div><div class="v5-h2" style="margin-top:4px">${Number(a.pending_events || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Open decisions</div><div class="v5-h2" style="margin-top:4px">${Number(a.open_decisions || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Last run</div><div class="v5-h2" style="margin-top:4px">${esc(a.last_run_at ? agoShort(now, a.last_run_at) : 'Not yet')}</div></div></div><section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Recent passes</h2><button type="button" class="v5-link" data-v5-view="knowledge" onclick="window.__hiveV5SettingsTab?.('knowledge')">Open Knowledge Base</button></div><div class="v5-card">${hist.length ? hist.map(h => `<div class="v5-srow"><span class="v5-dot${h.llm_error ? ' alert' : ' good'}"></span><span class="v5-trunc">${esc(cleanLabel(h.summary_text || 'Consolidation pass'))}</span><span class="v5-meta">${esc(h.at ? agoShort(now, h.at) : '')}</span></div>`).join('') : '<div class="v5-pad"><span class="v5-muted">No consolidation passes recorded yet.</span></div>'}</div></section>`;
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
  close: ico('<line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>', 16, 1.85),
  expand: ico('<polyline points="15 3 21 3 21 9"/><polyline points="9 21 3 21 3 15"/><line x1="21" y1="3" x2="14" y2="10"/><line x1="3" y1="21" x2="10" y2="14"/>', 15, 1.8),
  collapse: ico('<polyline points="4 14 10 14 10 20"/><polyline points="20 10 14 10 14 4"/><line x1="14" y1="10" x2="21" y2="3"/><line x1="3" y1="21" x2="10" y2="14"/>', 15, 1.8),
  back: ico('<polyline points="15 18 9 12 15 6"/>', 16, 1.85),
  fwd: ico('<polyline points="9 18 15 12 9 6"/>', 16, 1.85),
  reload: ico('<polyline points="23 4 23 10 17 10"/><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"/>', 15, 1.8),
  bookmark: ico('<path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>', 15, 1.8),
  crosshair: ico('<circle cx="12" cy="12" r="7"/><line x1="12" y1="2" x2="12" y2="6"/><line x1="12" y1="18" x2="12" y2="22"/><line x1="2" y1="12" x2="6" y2="12"/><line x1="18" y1="12" x2="22" y2="12"/>', 16, 1.8),
  ext: ico('<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/>', 15, 1.8),
  search: ico('<circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>', 15, 1.8),
  alert: ico('<path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"/><line x1="12" y1="9" x2="12" y2="13"/><line x1="12" y1="17" x2="12.01" y2="17"/>', 12, 1.8),
  file: ico('<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>', 14, 1.6),
  folder: ico('<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>', 14, 1.6),
  terminal: ico('<polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/>', 14, 1.7),
  browser: ico('<circle cx="12" cy="12" r="9"/><line x1="3" y1="12" x2="21" y2="12"/><path d="M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>', 14, 1.6),
  changes: ico('<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.5 6h5a4.5 4.5 0 0 1 4.5 4.5v5"/><path d="M6 8.5v9"/>', 14, 1.6),
  subagents: ico('<circle cx="12" cy="8" r="4"/><path d="M5 20a7 7 0 0 1 14 0"/>', 14, 1.6),
  chevRight: ico('<polyline points="9 18 15 12 9 6"/>', 13, 1.8),
  chevDown: ico('<polyline points="6 9 12 15 18 9"/>', 13, 1.8),
};

const RP_MIN_W = 320, RP_MAX_W = 860, RP_DEFAULT_W = 400, RP_W_KEY = 'hive.v5.rightPanelWidth', RP_OPEN_KEY = 'hive.v5.rightPanelOpen', RP_TAB_KEY = 'hive.v5.rightPanelTab', RP_TABS = ['empty', 'subagents', 'files', 'changes', 'browser', 'terminal'];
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
    return RP_TABS.includes(v) ? v : '';
  } catch { return ''; }
};

const agoShort = (now, at) => { if (!at) return ''; const m = Math.max(0, (now - at) / 60000); return m < 1 ? 'now' : m < 60 ? `${m | 0}m` : m < 1440 ? `${m / 60 | 0}h` : `${m / 1440 | 0}d`; };
const fmtBytes = n => { const b = Number(n) || 0; return b < 1024 ? `${b} B` : b < 1048576 ? `${(b / 1024).toFixed(1).replace(/\.0$/, '')} KB` : `${(b / 1048576).toFixed(1).replace(/\.0$/, '')} MB`; };

const isMarkdownPath = p => /\.(?:md|markdown|mdx)$/i.test(String(p || ''));
export const isNonRepoArtifactPath = p => /^\/?(?:api\/files\/|var\/lib\/hive\/|private\/var\/|tmp\/|var\/folders\/)/i.test(String(p || '').replace(/\\/g, '/').trim());
const MENTION_EXTS = new Set([
  'md', 'markdown', 'mdx', 'txt', 'pdf', 'html', 'htm', 'sh', 'bash', 'zsh',
  'rs', 'swift', 'py', 'js', 'mjs', 'cjs', 'ts', 'tsx', 'jsx', 'svelte',
  'json', 'toml', 'yaml', 'yml', 'css', 'scss', 'sql', 'c', 'h', 'cpp', 'go',
  'java', 'kt', 'csv', 'tsv', 'xml', 'png', 'jpg', 'jpeg', 'webp', 'svg',
  'mp4', 'm4v', 'mov', 'webm', 'ogv', 'mp3', 'm4a', 'wav', 'ogg', 'flac', 'aac',
]);
const MENTION_RE = /(?<![A-Za-z0-9_@:/])((?:\.\/|\.\.\/|~\/|\/)?(?:[A-Za-z0-9_.-]+\/)*[A-Za-z0-9_][A-Za-z0-9_.-]*\.([A-Za-z0-9]{1,8}))(?![A-Za-z0-9_/])/g;
const API_FILE_RE = /(?<![A-Za-z0-9_])(\/api\/files\/[A-Za-z0-9_.-]+)(?![A-Za-z0-9_.-])/g;

export function extractSessionMentionedFiles(tasks = [], subagents = []) {
  const byKey = new Map();
  const addMatch = (rawPath, ts) => {
    const p = String(rawPath || '').replace(/^\.\//, '').trim();
    if (!p) return;
    const key = p.toLowerCase(), cur = byKey.get(key);
    if (cur) { if (ts > cur.ts) cur.ts = ts; return; }
    byKey.set(key, { path: p, relPath: p, name: p.split(/[\\/]/).pop() || p, size: 0, ts });
  };
  const sources = [
    ...(Array.isArray(tasks) ? tasks : []).map(t => ({ blob: [t?.outcome, t?.outcome_html, t?.progress, t?.quote].filter(Boolean).join('\n'), ts: Number(t?.updated || t?.completed_at || t?.at || 0) })),
    ...(Array.isArray(subagents) ? subagents : []).map(s => ({ blob: [s?.outcome, s?.summary, s?.activity, s?.prompt].filter(Boolean).join('\n'), ts: Number(s?.updated || s?.completed_at || s?.at || 0) })),
  ];
  for (const { blob, ts } of sources) {
    if (!blob) continue;
    MENTION_RE.lastIndex = 0;
    let m;
    while ((m = MENTION_RE.exec(blob))) {
      const p = m[1].replace(/^\.\//, ''), ext = m[2].toLowerCase();
      if (!MENTION_EXTS.has(ext) || /^v?\d+(?:\.\d+)+$/i.test(p)) continue;
      const before = blob.slice(Math.max(0, m.index - 16), m.index).toLowerCase();
      if (before.includes('://') || before.includes('www.') || before.includes('@')) continue;
      addMatch(p, ts);
    }
    API_FILE_RE.lastIndex = 0;
    while ((m = API_FILE_RE.exec(blob))) addMatch(m[1], ts);
  }
  return [...byKey.values()].sort((a, b) => (b.ts - a.ts) || ((isMarkdownPath(a.name) ? 0 : 1) - (isMarkdownPath(b.name) ? 0 : 1)) || a.path.localeCompare(b.path)).slice(0, 32);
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
  const sorted = sortProjectFiles(files).filter(f => !isNonRepoArtifactPath(f.relPath || f.path));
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
    for (const d of node.dirs) finalize(d);
    while (node.name && node.files.length === 0 && node.dirs.length === 1) {
      const only = node.dirs[0];
      node.name = `${node.name}/${only.name}`; node.path = only.path; node.dirs = only.dirs; node.files = only.files;
    }
    node.dirs.sort((a, b) => a.name.localeCompare(b.name));
    node.files.sort((a, b) => ((isMarkdownPath(a.name) ? 0 : 1) - (isMarkdownPath(b.name) ? 0 : 1)) || a.name.localeCompare(b.name));
    let count = node.files.length;
    for (const d of node.dirs) count += d.fileCount;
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
  const kind = String(el?.kind || '').trim().toLowerCase();
  const label = String(el?.label || '').replace(/\s+/g, ' ').trim();
  const tag = String(el?.tag || el?.tagName || '').trim().toLowerCase();
  if (kind === 'image' || tag === 'img') {
    const nm = label || 'Image';
    return `Image: ${nm.length > 26 ? `${nm.slice(0, 25)}…` : nm}`;
  }
  if (kind === 'widget' || kind === 'diff' || kind === 'table' || kind === 'code' || kind === 'chart') {
    const prefix = { widget: 'Widget', diff: 'Diff', table: 'Table', code: 'Code', chart: 'Chart' }[kind];
    if (label && label.toLowerCase() !== prefix.toLowerCase()) {
      return `${prefix}: ${label.length > 24 ? `${label.slice(0, 23)}…` : label}`;
    }
    return prefix;
  }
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
  const kind = String(el.kind || '').trim().toLowerCase();
  const src = String(el.src || '').trim();
  const label = String(el.label || '').replace(/\s+/g, ' ').trim();
  const text = String(el.text || '').replace(/\s+/g, ' ').trim().slice(0, 160);
  if (kind === 'image' || src) {
    const title = label || 'Image';
    return `> Selected image: \`${title}\`${src ? ` (${src})` : ''}${text && text !== title ? ` — “${text}”` : ''}`;
  }
  const chip = el.chip || formatPickedElementChip(el);
  const selector = String(el.selector || '').trim();
  const url = String(el.url || '').trim();
  const meta = [selector ? `selector: \`${selector}\`` : '', url ? `url: ${url}` : ''].filter(Boolean).join(', ');
  return `> Selected element: \`${chip}\`${meta ? ` (${meta})` : ''}${text ? ` — “${text}”` : ''}`;
}

export function sanitizeSubagentText(raw) {
  let s = String(raw || '').replace(/<SYSTEM_MESSAGE>[\s\S]*?<\/SYSTEM_MESSAGE>/gi, '').replace(/<RULE\[[^\]]+\]>[\s\S]*?<\/RULE\[[^\]]+\]>/gi, '');
  s = s.replace(/(?:^|\n)The owner's Hive rules here:[\s\S]*?(?=\n\n|$)/gi, '').replace(/(?:^|\n)\[System Vitals[^\]]*\][^\n]*/gi, '').replace(/(?:^|\n)You are running as a subagent,\s+invoked by a caller agent[^\n]*/gi, '').replace(/^[ \t]*(?:•|-|\*)?[ \t]*R\d{2,4}\b[^\n]*$/gm, '');
  s = s.replace(/(?:\[failover\]\s*)?Auto-switched provider\s+from\s+([^\s.,;]+)\s+to\s+([^\s.,;]+)[^\n]*(?:Upgrade to[^\n]*)?/gi, 'Switched provider: $1 → $2.');
  return s.replace(/\n{3,}/g, '\n\n').trim();
}
export const sanitizeSubagentLogRows = rows => (Array.isArray(rows) ? rows : []).map(r => (!r || typeof r !== 'object' || typeof r.text !== 'string' || r.text.trim().startsWith('{')) ? r : (() => { const cleaned = sanitizeSubagentText(r.text); return cleaned ? { ...r, text: cleaned } : null; })()).filter(Boolean);

function renderSubagentsPane({ subagents = [], openSubId = '', openSubTranscript = null, now = Date.now(), esc }) {
  if (openSubId) {
    const cur = subagents.find(s => matchSubagentRef(s, openSubId)), trSub = openSubTranscript?.subagent || null;
    const mergedSub = cur || trSub ? { ...(cur || {}), ...(trSub || {}), task_id: Number(trSub?.task_id || cur?.task_id || 0), needs_kind: trSub?.needs_kind || cur?.needs_kind || '', needs_is_error: Boolean(trSub?.needs_is_error || cur?.needs_is_error), why: trSub?.why || cur?.why || '', need: trSub?.need || cur?.need || '', human_required: Boolean(trSub?.human_required || cur?.human_required), status: trSub?.status || cur?.status || '' } : null;
    const name = openSubTranscript?.name || cur?.name || 'Subagent', rawSt = mergedSub ? (isSubWorking(mergedSub) ? 'Running' : (subNeedsLabel(mergedSub) || agoShort(now, mergedSub.updated) || 'Done')) : '', subTaskId = Number(mergedSub?.task_id || 0);
    const whyTxt = sanitizeSubagentText(mergedSub?.why || ''), needTxt = sanitizeSubagentText(mergedSub?.need || '');
    const isOwnerWait = Boolean(mergedSub && isSubOwnerWaiting(mergedSub)), isPausedOrErr = Boolean(mergedSub && (mergedSub.status === 'needs' || isSubError(mergedSub))), canRetry = Boolean(subTaskId > 0 && (isPausedOrErr || /^(?:stopped|error|failed|needs|idle)$/i.test(String(mergedSub?.status || ''))));
    const openTaskBtn = (isOwnerWait && subTaskId > 0) ? `<div class="v5-acts" style="margin-top:8px"><button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-task="${subTaskId}">Open task</button></div>` : '';
    const pauseSummaryHtml = ((isPausedOrErr && (whyTxt || needTxt)) || openTaskBtn) ? `<div class="v5-sub-pause">${needTxt ? `<div class="v5-sub-pause-need">${esc(needTxt)}</div>` : ''}${whyTxt && whyTxt !== needTxt ? `<div class="v5-meta v5-sub-failover-note" style="white-space:normal;margin-top:4px">${esc(whyTxt)}</div>` : ''}${openTaskBtn}</div>` : '';
    const hdrActs = [
      canRetry ? `<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-retry="${subTaskId}" title="Retry subagent">Retry</button>` : '',
      subTaskId > 0 ? `<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-dismiss="${subTaskId}" title="Dismiss subagent">Dismiss</button>` : '',
      '<button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-refresh="1" title="Refresh">Refresh</button>',
    ].filter(Boolean).join('');
    const body = openSubTranscript?.loading ? '<div class="v5-rp-empty">Loading subagent transcript…</div>' : (openSubTranscript?.html || '<div class="v5-rp-empty">No recorded messages for this subagent yet.</div>');
    const waitReplyHtml = (isOwnerWait && subTaskId > 0) ? `<div class="v5-composer-dock v5-dock-clean" style="padding:8px 12px 10px"><form id="v5-sub-reply-form" class="v5-sess-comp v5-sub-reply-form" data-v5-sub-task-id="${subTaskId}"><div class="v5-comp-row"><input id="v5-sub-reply-inp" type="text" placeholder="Reply to ${esc(cleanLabel(name))}…" aria-label="Reply to ${esc(cleanLabel(name))}"><button type="submit" class="v5-send" aria-label="Send reply" title="Send reply">${IC.send}</button></div></form></div>` : '';
    return `<div class="v5-rp-subhead v5-rp-subhead-detail"><div class="v5-rp-subnav"><button type="button" class="v5-qbtn v5-sub-ibtn" data-v5-sub-back="1">← Subagents</button><div class="v5-acts" style="gap:6px">${hdrActs}</div></div><div class="v5-rp-submeta"><span class="v5-rp-stitle" title="${esc(cleanLabel(name))}">${esc(cleanLabel(name))}</span>${rawSt ? `<span class="v5-meta">${esc(rawSt)}</span>` : ''}</div></div>${pauseSummaryHtml}<div class="v5-rp-scroll"><div class="v5-rp-pad v5-logs-wrap">${body}</div></div>${waitReplyHtml}`;
  }
  if (!subagents.length) return '<div class="v5-rp-scroll"><div class="v5-rp-empty">No subagents for this session yet.</div></div>';
  const isMobRp = (() => { try { const w = globalThis.window; return Boolean((w && Number(w.innerWidth) > 0 && Number(w.innerWidth) <= 900) || (w?.matchMedia || globalThis.matchMedia)?.('(max-width: 900px)')?.matches); } catch { return false; } })();
  const isPausedSub = s => Boolean(s && (s.status === 'needs' || isSubError(s)) && Number(s.task_id) > 0);
  const pausedSubs = subagents.filter(isPausedSub);
  const bulkBar = pausedSubs.length > 0
    ? `<div class="v5-rp-subhead"><span class="v5-meta">${pausedSubs.length} paused</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-sub-resume-all="1">Resume paused (${pausedSubs.length})</button><button type="button" class="v5-qbtn" data-v5-sub-dismiss-all="1">Dismiss paused</button></div></div>`
    : '';
  const rows = subagents.map(s => {
    const isWork = isSubWorking(s), isErr = isSubError(s), isOwnerWait = isSubOwnerWaiting(s), isOtherPause = !isErr && !isOwnerWait && s?.status === 'needs';
    const meta = (isMobRp && !isWork && !isErr && !isOwnerWait && !isOtherPause) ? '' : [s.model, s.effort].map(x => String(x || '').trim()).filter(Boolean).join(', ');
    const needsLbl = subNeedsLabel(s);
    const stHtml = isWork
      ? '<span class="v5-meta">Running</span>'
      : (isErr ? `<span class="v5-exc alert">${esc(needsLbl || 'Error')}</span>`
        : (isOwnerWait ? `<span class="v5-exc">${esc(needsLbl || 'Waiting on you')}</span>`
          : (isOtherPause ? `<span class="v5-meta">${esc(needsLbl || 'Paused')}</span>`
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

const CODE_EXT_LANG = { py: 'py', pyw: 'py', pyi: 'py', rs: 'rs', swift: 'swift', ts: 'js', tsx: 'js', js: 'js', jsx: 'js', mjs: 'js', cjs: 'js', html: 'html', htm: 'html', svelte: 'html', svg: 'html', css: 'css', scss: 'css', sass: 'css', less: 'css', json: 'json', jsonc: 'json', jsonl: 'json', yaml: 'cfg', yml: 'cfg', toml: 'cfg', ini: 'cfg', conf: 'cfg', env: 'cfg', sh: 'sh', bash: 'sh', zsh: 'sh', fish: 'sh', sql: 'sql', sqlite: 'sql', db: 'sql', c: 'c', cc: 'c', cpp: 'c', cxx: 'c', h: 'c', hpp: 'c', go: 'go', rb: 'rb', java: 'java', kt: 'java', md: 'md', markdown: 'md', mdx: 'md' };
const TOK_KW = new Set('as async await break case catch class const continue crate def default defer do elif else enum except export extends false finally fn for from func function go guard if impl import in interface is let loop match mod mut nil none null of or package pub public private protected raise return self static struct super switch then throw throws trait true try type typeof use var void where while with yield select from join inner left right outer on group order by limit insert into update delete create table alter drop'.split(' '));
const langOfPath = p => { const b = String(p || '').split('#')[0].split('?')[0].trim().toLowerCase().split(/[\\/]/).pop() || ''; return b.startsWith('.env') ? 'cfg' : (CODE_EXT_LANG[b.includes('.') ? b.split('.').pop() : ''] || ''); };
export function highlightCodeLineHtml(line, cleanPath, esc) {
  const s = String(line || ''), lang = langOfPath(cleanPath);
  if (!s) return ' ';
  if (!lang) return esc(s);
  if (lang === 'md' && /^\s{0,3}#{1,6}\s/.test(s)) return `<span class="v5-tok-tag">${esc(s)}</span>`;
  const comPart = ['py', 'sh', 'cfg', 'rb'].includes(lang) ? '#.*$' : (lang === 'sql' ? '--.*$|\\/\\*.*?\\*\\/' : (lang === 'html' ? '<!--.*?-->' : '\\/\\/.*$|\\/\\*.*?\\*\\/'));
  const re = new RegExp(`(${comPart})|("(?:\\\\.|[^"\\\\])*"|'(?:\\\\.|[^'\\\\])*'|\`[^\`]*\`)|(<\\/?[A-Za-z][\\w:-]*)|\\b(0x[\\da-fA-F]+|\\d+(?:\\.\\d+)?)\\b|([A-Za-z_][\\w$-]*(?=\\s*(?::\\s*|\\()))|([A-Za-z_][\\w$]*)`, 'g');
  let out = '', last = 0, m;
  while ((m = re.exec(s)) !== null) {
    if (m.index > last) out += esc(s.slice(last, m.index));
    const tok = m[0];
    if (m[1]) out += `<span class="v5-tok-com">${esc(tok)}</span>`;
    else if (m[2]) { const isKey = ['json', 'cfg'].includes(lang) && /^\s*:/.test(s.slice(re.lastIndex)); out += `<span class="v5-tok-${isKey ? 'key' : 'str'}">${esc(tok)}</span>`; }
    else if (m[3]) out += `<span class="v5-tok-tag">${esc(tok)}</span>`;
    else if (m[4]) out += `<span class="v5-tok-num">${esc(tok)}</span>`;
    else if (m[5]) { const nextCh = s.slice(re.lastIndex).trimStart()[0]; if (nextCh === '(') out += `<span class="v5-tok-${TOK_KW.has(tok) ? 'kw' : 'fn'}">${esc(tok)}</span>`; else out += ['cfg', 'css', 'json'].includes(lang) ? `<span class="v5-tok-key">${esc(tok)}</span>` : (TOK_KW.has(tok) ? `<span class="v5-tok-kw">${esc(tok)}</span>` : esc(tok)); }
    else if (m[6]) out += TOK_KW.has(tok.toLowerCase()) && (lang === 'sql' || TOK_KW.has(tok)) ? `<span class="v5-tok-kw">${esc(tok)}</span>` : esc(tok);
    else out += esc(tok);
    last = re.lastIndex;
  }
  if (last < s.length) out += esc(s.slice(last));
  return out || ' ';
}
function renderCodeLinesHtml(text, cleanPath, findQuery, esc, targetLine = null, targetLineEnd = null) {
  const lines = String(text || '').split('\n'), q = String(findQuery || '').trim().toLowerCase(), tl = Number(targetLine || 0) > 0 ? Number(targetLine) : null, tle = tl ? Math.max(tl, Number(targetLineEnd || tl)) : null;
  const capped = lines.slice(0, tl && tl > 1200 ? Math.min(lines.length, tl + 100) : 1200);
  const rows = capped.map((line, idx) => {
    const ln = idx + 1, hit = q && line.toLowerCase().includes(q), isTarget = Boolean(tl && ln >= tl && ln <= tle);
    return `<div id="v5-code-line-${ln}" data-v5-line="${ln}" class="v5-code-line${hit ? ' is-match' : ''}${isTarget ? ' is-target' : ''}"><span class="v5-code-ln">${ln}</span><code class="v5-code-txt">${highlightCodeLineHtml(line, cleanPath, esc)}</code><button type="button" class="v5-line-quote" data-v5-quote-path="${esc(cleanPath)}" data-v5-quote-line="${ln}" data-v5-quote-text="${esc(line.trim().slice(0, 140))}" title="Quote line into composer">Quote</button></div>`;
  }).join('');
  return `<div class="v5-code-lines">${rows}${lines.length > capped.length ? `<div class="v5-rp-empty">Showing first ${capped.length} of ${lines.length} lines.</div>` : ''}</div>`;
}

const countDiffStats = d => { let added = 0, removed = 0; for (const l of String(d || '').split('\n')) { if (l.startsWith('+') && !l.startsWith('+++')) added++; else if (l.startsWith('-') && !l.startsWith('---')) removed++; } return { added, removed }; };
const STEP_EDIT_VERB_RE = /^(?:edit(?:ed)?|write|wrote|patch(?:ed)?|create[d]?|update[d]?|modif(?:y|ied))\b/i;
function renderFilesPane({ fileState = {}, projectFiles = [], projectArtifacts = [], mentionedFiles = [], filesLoading = false, filesError = '', fileFilter = '', fileFindOpen = false, fileFindQuery = '', expandedDirs = null, projectSlug = '', renderMd, esc }) {
  const { path = '', loading = false, error = '', data = null, mode = 'rendered', viewMode = 'file', diff = '', diffLoading = false, copied = false, targetLine = null, targetLineEnd = null } = fileState;
  if (path) {
    const cleanPath = parseFileLineTarget(data?.path || path).path, name = data?.name || cleanPath.split(/[\\/]/).filter(Boolean).pop() || 'File', isDiff = viewMode === 'diff';
    const hasToggle = Boolean(!isDiff && data && (data.kind === 'markdown' || (data.kind === 'html' && typeof data.content === 'string')));
    const canFind = Boolean(!isDiff && data && ['markdown', 'code', 'text'].includes(data.kind) && typeof data.content === 'string' && data.content.length > 0);
    const srcLbl = data?.source === 'mac' ? 'Mac' : data?.source === 'windows' ? 'Windows' : (data?.source === 'vm' || data?.source === 'server' ? 'Cloud' : ''), dlHref = data?.raw_url ? `${data.raw_url}${String(data.raw_url).includes('?') ? '&' : '?'}download=1` : '';
    const viewToggle = (projectSlug || diff || isDiff) ? `<div class="v5-tabs" role="group" aria-label="File or diff view"><button type="button" class="v5-tbtn${isDiff ? ' on' : ''}" data-v5-file-view="diff">Diff</button><button type="button" class="v5-tbtn${!isDiff ? ' on' : ''}" data-v5-file-view="file">Full file</button></div>` : '';
    const toggleHtml = hasToggle ? `<div class="v5-tabs" role="group" aria-label="View mode"><button type="button" class="v5-tbtn${mode !== 'raw' ? ' on' : ''}" data-v5-file-mode="rendered">${data.kind === 'markdown' ? 'Preview' : 'Rendered'}</button><button type="button" class="v5-tbtn${mode === 'raw' ? ' on' : ''}" data-v5-file-mode="raw">${data.kind === 'markdown' ? 'Source' : 'Raw'}</button></div>` : '';
    const findBtn = canFind ? `<button type="button" class="v5-qbtn v5-br-ibtn${fileFindOpen ? ' on' : ''}" data-v5-file-find-toggle="1" aria-label="Search in file" title="Search in file">${RP_IC.search}</button>` : '';
    const lineJumpForm = canFind ? `<form id="v5-file-line-form" class="v5-line-jump-form"><input id="v5-file-line-inp" class="v5-in v5-line-jump-in" type="text" inputmode="numeric" value="${targetLine ? String(targetLine) : ''}" placeholder="Jump to :line" aria-label="Jump to line" title="Jump to line number" autocomplete="off"></form>` : '';
    const fq = String(fileFindQuery || '').trim().toLowerCase(), matchCount = canFind && fq ? String(data.content || '').split('\n').filter(l => l.toLowerCase().includes(fq)).length : 0;
    const findBar = canFind && fileFindOpen ? `<div class="v5-rp-find">${RP_IC.search}<input id="v5-file-find-inp" class="v5-in" type="search" value="${esc(fileFindQuery)}" placeholder="Search in file…" aria-label="Search in file">${fq ? `<span class="v5-meta">${matchCount} ${matchCount === 1 ? 'line' : 'lines'}</span>` : ''}</div>` : '';
    const rawCrumbs = renderBreadcrumbsHtml(cleanPath, esc), fIco = fileTypeIconSvg(cleanPath);
    const crumbsHtml = rawCrumbs ? rawCrumbs.replace('<span class="v5-crumb-leaf"', `${fIco}<span class="v5-crumb-leaf"`) : `<nav class="v5-fcrumbs" aria-label="File path">${fIco}<span class="v5-crumb-leaf" title="${esc(cleanPath)}">${esc(name)}</span></nav>`;
    const dStat = diff ? countDiffStats(diff) : { added: 0, removed: 0 }, diffStatHtml = `${dStat.added > 0 ? `<span class="v5-diff-stat-add">+${dStat.added}</span>` : ''}${dStat.removed > 0 ? `<span class="v5-diff-stat-del">-${dStat.removed}</span>` : ''}`;
    const errBody = `<div class="v5-rp-pad"><div class="fv-err"><div class="fv-err-msg">${esc(error)}</div><code class="fv-err-path">${esc(cleanPath)}</code><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button><button type="button" class="v5-qbtn" data-v5-file-browse="1">Browse project files</button></div></div></div>`;
    const renderFullData = () => {
      const baseDir = cleanPath.startsWith('/') && !cleanPath.startsWith('/api/files/') && cleanPath.includes('/') ? (cleanPath.slice(0, cleanPath.lastIndexOf('/')) || '/') : '';
      if (data.kind === 'markdown') return (mode === 'raw' || fq || targetLine) ? renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc, targetLine, targetLineEnd) : `<div class="v5-rp-pad fv-md">${renderMd ? renderMd(data.content || '', esc, { baseDir, project: projectSlug }) : renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc, targetLine, targetLineEnd)}</div>`;
      if (data.kind === 'code' || data.kind === 'text') return renderCodeLinesHtml(data.content || '', cleanPath, fileFindQuery, esc, targetLine, targetLineEnd);
      if (data.kind === 'image' && data.raw_url) return `<div class="v5-rp-pad"><button type="button" class="ev-shot" data-v5-file-lightbox="1" style="display:inline-flex;flex-direction:column;align-items:flex-start;gap:6px;padding:0;border:0;background:transparent;max-width:100%"><img src="${esc(data.raw_url)}" alt="${esc(name)}" style="width:auto;height:auto;max-width:100%;max-height:480px;object-fit:contain;align-self:flex-start;border-radius:10px;border:1px solid var(--line)"><span>${esc(name)}</span></button></div>`;
      if (data.kind === 'video' && data.raw_url) return `<div class="v5-rp-pad"><video class="v5-rp-video" controls playsinline preload="auto" src="${esc(data.raw_url)}" style="width:100%;max-height:70vh;border-radius:10px;background:#090b10;display:block"></video></div>`;
      if (data.kind === 'audio' && data.raw_url) return `<div class="v5-rp-pad"><audio class="v5-rp-audio" controls preload="auto" src="${esc(data.raw_url)}" style="width:100%"></audio></div>`;
      if (data.kind === 'pdf') return `<iframe class="v5-rp-frame" src="${esc(data.raw_url)}" title="${esc(name)}" allowfullscreen></iframe>`;
      if (data.kind === 'html') return mode === 'raw' && typeof data.content === 'string' ? renderCodeLinesHtml(data.content, cleanPath, fileFindQuery, esc, targetLine, targetLineEnd) : `<iframe class="v5-rp-frame" sandbox="allow-scripts allow-popups" allow="fullscreen; autoplay" allowfullscreen src="${esc(data.raw_url)}" title="${esc(name)}"></iframe>`;
      return `<div class="v5-rp-empty"><p style="margin:0 0 10px">Binary file preview is not supported inline.</p>${dlHref ? `<a class="v5-pbtn" href="${esc(dlHref)}" download="${esc(name)}">Download file</a>` : ''}</div>`;
    };
    const body = isDiff ? (diffLoading && !diff ? '<div class="v5-rp-empty">Loading diff…</div>' : (diff ? renderDiffLinesHtml(diff, cleanPath, esc) : (data ? `<div class="v5-rp-subhead"><span class="v5-meta">No uncommitted diff available — showing full file.</span></div>${renderFullData()}` : (loading ? '<div class="v5-rp-empty">Loading diff…</div>' : (error ? errBody : '<div class="v5-rp-empty">No diff available for this file.</div>'))))) : ((loading && !data) ? '<div class="v5-rp-empty">Loading file…</div>' : (error ? errBody : (data ? renderFullData() : '')));
    const isFrame = Boolean(!isDiff && data && (data.kind === 'pdf' || (data.kind === 'html' && mode !== 'raw'))), openAct = data?.raw_url ? `<a href="${esc(data.raw_url)}" target="_blank" rel="noopener" title="Open file in new tab">Open</a>` : '', revealAct = !isNonRepoArtifactPath(cleanPath) ? `<button type="button" data-v5-file-reveal="${esc(cleanPath)}">Reveal in files</button>` : '';
    const menuHtml = `<details class="ov-menu v5-rp-fmenu"><summary aria-label="File actions" title="File actions">•••</summary><div class="ov-pop">${lineJumpForm}${revealAct}${openAct}<button type="button" data-v5-file-copy="1">${copied ? 'Copied' : 'Copy path'}</button>${dlHref ? `<a href="${esc(dlHref)}" download="${esc(name)}">Download</a>` : ''}<button type="button" data-v5-file-browse="1">Project files</button></div></details>`;
    return `<div class="v5-rp-fhead v5-rp-fhead-compact"><div class="v5-rp-fhead-l">${crumbsHtml}${diffStatHtml}${targetLine ? `<span class="v5-meta">L${targetLine}${targetLineEnd && targetLineEnd > targetLine ? `-${targetLineEnd}` : ''}</span>` : ''}${data?.truncated ? '<span class="v5-exc alert">Truncated</span>' : ''}</div><div class="v5-rp-fhead-r">${viewToggle}${toggleHtml}${findBtn}${menuHtml}</div></div>${findBar}<div class="v5-rp-scroll${isFrame ? ' is-frame' : ''}">${body}</div>`;
  }
  const allSorted = sortProjectFiles(projectFiles);
  const sorted = allSorted.filter(f => !isNonRepoArtifactPath(f.relPath || f.path));
  const extraScratch = allSorted.filter(f => isNonRepoArtifactPath(f.relPath || f.path));
  const isApiFile = p => String(p || '').trim().toLowerCase().startsWith('/api/files/');
  const combinedMent = [...(Array.isArray(projectArtifacts) ? projectArtifacts : []), ...(Array.isArray(mentionedFiles) ? mentionedFiles : []), ...extraScratch].sort((a, b) => (Number(b?.ts || b?.modified || b?.at || 0) - Number(a?.ts || a?.modified || a?.at || 0)) || ((isApiFile(b?.path) ? 1 : 0) - (isApiFile(a?.path) ? 1 : 0)));
  const seenMent = new Set(), seenArtBase = new Set(), mergedMent = [];
  for (const f of combinedMent) {
    const fp = String(f?.path || f?.url || f?.relPath || '').trim(), key = fp.replace(/^\/+/, '').toLowerCase();
    if (!key || seenMent.has(key)) continue;
    const base = String(f?.name || fp).split(/[\\/]/).pop().replace(/^\d+-/, '').toLowerCase();
    const isArt = isNonRepoArtifactPath(fp) || Boolean(f?.source);
    if (isArt && base && seenArtBase.has(base)) continue;
    seenMent.add(key); if (isArt && base) seenArtBase.add(base);
    mergedMent.push({ ...f, path: fp, name: String(f?.name || fp.split(/[\\/]/).pop() || fp).trim(), relPath: String(f?.relPath || f?.name || fp).trim() });
  }
  const q = String(fileFilter || '').trim().toLowerCase();
  const filtered = q ? sorted.filter(f => `${f.name} ${f.relPath}`.toLowerCase().includes(q)) : sorted;
  const filteredMent = q ? mergedMent.filter(f => `${f.name} ${f.relPath} ${f.path}`.toLowerCase().includes(q)) : mergedMent;
  const mentHtml = filteredMent.length
    ? `<div class="v5-rp-sec-hd"><span class="v5-meta">Mentioned in session</span><span class="v5-meta">${filteredMent.length}</span></div><div class="v5-rp-list">${filteredMent.map(f => `<button type="button" class="v5-srow v5-tree-file" data-v5-open-file="${esc(f.path)}" title="${esc(f.taskTitle ? `${f.name} — ${f.taskTitle}` : f.path)}">${fileTypeIconSvg(f.name || f.relPath || f.path)}<span class="v5-trunc">${esc(f.name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${f.size ? `<span class="v5-meta">${esc(fmtBytes(f.size))}</span>` : ''}<span class="v5-chev">${CHEV}</span></span></button>`).join('')}</div>`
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
      rowsArr.push(`<button type="button" class="v5-srow v5-tree-file" data-v5-open-file="${esc(f.path)}" style="padding-left:${fPad}px" title="${esc(f.relPath)}">${fileTypeIconSvg(f.relPath || f.path || f.name)}<span class="v5-trunc">${esc(f.name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${f.size ? `<span class="v5-meta">${esc(fmtBytes(f.size))}</span>` : ''}<span class="v5-chev">${CHEV}</span></span></button>`);
    }
  };
  walkTree(tree, 0);
  const rows = rowsArr.join('');
  const treeHead = mentHtml && rows ? `<div class="v5-rp-sec-hd"><span class="v5-meta">Project files</span><span class="v5-meta">${filtered.length}</span></div>` : '';
  const listBody = filesLoading && !sorted.length && !mentHtml
    ? '<div class="v5-rp-empty">Loading project files…</div>'
    : (filesError && !sorted.length && !mentHtml ? `<div class="v5-rp-empty">${esc(filesError)}</div>` : ((mentHtml || rows) ? `${mentHtml}${treeHead}${rows ? `<div class="v5-rp-list v5-file-tree" role="tree" aria-label="Project files">${rows}</div>` : ''}` : `<div class="v5-rp-empty">${projectSlug ? 'No project files found.' : 'Select a project or click any file path in an outcome to open it here.'}</div>`));
  return `<div class="v5-rp-subhead"><input id="v5-files-q" class="v5-in" style="flex:1;height:30px" type="search" value="${esc(fileFilter)}" placeholder="Filter project files…" aria-label="Filter project files"><button type="button" class="v5-qbtn" data-v5-qopen-open="1" title="Quick open file (⌘P)"><span class="v5-kbd-hint">⌘P</span></button><button type="button" class="v5-qbtn" data-v5-files-refresh="1">Refresh</button></div><div class="v5-rp-scroll">${listBody}</div>`;
}

const RP_DIFF_PLUMBING_RE = /^(?:diff --git |diff |index |--- |\+\+\+ |---$|\+\+\+$|old mode |new mode |new file mode |deleted file mode |similarity index |dissimilarity index |rename from |rename to |copy from |copy to )/;
function renderDiffLinesHtml(diffText, filePath, esc) {
  const lines = String(diffText || '').replace(/\r\n/g, '\n').split('\n');
  let curLine = 0, seenHunk = false;
  const rows = lines.map(raw => {
    if (raw === '@@' || raw.startsWith('@@ ')) {
      const hunk = raw.match(/^@@ -\d+(?:,\d+)? \+(\d+)/);
      if (hunk) curLine = Number(hunk[1]) || 1;
      const sep = seenHunk ? '<div class="diff-sep" aria-hidden="true"></div>' : '';
      seenHunk = true;
      return sep;
    }
    if (!seenHunk && RP_DIFF_PLUMBING_RE.test(raw)) return '';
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
    return `<div class="v5-rp-subhead"><div class="v5-acts" style="min-width:0;flex:1"><button type="button" class="v5-qbtn" data-v5-changes-back="1">← Changes</button><span class="v5-rp-stitle" title="${esc(selectedFile)}">${esc(name)}</span></div><div class="v5-acts" style="flex:none"><button type="button" class="v5-qbtn" data-v5-open-file="${esc(selectedFile)}">Open file</button><button type="button" class="v5-qbtn" data-v5-quote-path="${esc(selectedFile)}" data-v5-quote-line="0" data-v5-quote-text="">Quote file</button></div></div><div class="v5-rp-scroll">${body}</div>`;
  }
  const label = isGit ? (branch ? `Changes (${branch})` : 'Changes') : 'Recent files';
  const rows = (files || []).map(f => {
    const p = String(f.path || ''), name = p.split(/[\\/]/).pop() || p;
    const added = Number(f.added || 0), removed = Number(f.removed || 0);
    const metaHtml = isGit
      ? `${added > 0 ? `<span class="v5-diff-stat-add">+${added}</span>` : ''}${removed > 0 ? `<span class="v5-diff-stat-del">-${removed}</span>` : ''}${!added && !removed ? `<span class="v5-meta">${esc(f.status || 'modified')}</span>` : ''}`
      : (f.modified_ms ? `<span class="v5-meta">${esc(agoShort(now, f.modified_ms))}</span>` : '');
    return `<button type="button" class="v5-srow v5-tree-file" data-v5-change-file="${esc(p)}" data-v5-change-git="${isGit ? '1' : '0'}" title="${esc(p)}">${fileTypeIconSvg(p)}<span class="v5-trunc">${esc(name)}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${metaHtml}<span class="v5-chev">${CHEV}</span></span></button>`;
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

function renderEmptyLauncherPane({ tabId = 'empty:1', subagents = [], esc }) {
  const actions = [
    ['files', 'Open File', RP_IC.file],
    ['terminal', 'Terminal', RP_IC.terminal],
    ['browser', 'Browser', RP_IC.browser],
    ['changes', 'Review Changes', RP_IC.changes],
  ];
  const actHtml = actions.map(([kind, label, icon]) => `<button type="button" class="v5-rp-launch-row" data-v5-launcher-act="${kind}" data-v5-launcher-tab="${esc(tabId)}" title="${esc(label)}"><span class="v5-rp-launch-ic">${icon}</span><span class="v5-trunc">${esc(label)}</span><span class="v5-chev">${CHEV}</span></button>`).join('');
  const allSubs = Array.isArray(subagents) ? subagents : [], activeSubs = sortSessionSubagents(allSubs.filter(isSubWorking)), pastCount = Math.max(0, allSubs.length - activeSubs.length);
  const subRowsHtml = activeSubs.length
    ? activeSubs.map(s => { const snip = String(s.activity || s.summary || '').trim(); return `<button type="button" class="v5-rp-launch-sub" data-v5-launcher-sub="${esc(s.id)}" data-v5-launcher-tab="${esc(tabId)}" title="${esc([s.name || 'Subagent', snip].filter(Boolean).join(' — '))}"><span class="v5-rp-launch-sub-top">${statusIconHtml('running')}<span class="v5-trunc">${esc(cleanLabel(s.name || 'Subagent'))}</span><span class="v5-meta">Running</span><span class="v5-chev">${CHEV}</span></span></button>`; }).join('')
    : '<div class="v5-rp-empty v5-rp-launch-empty">No active subagents</div>';
  const moreHtml = pastCount > 0 ? `<button type="button" class="v5-flat-row v5-flat-more" style="padding:8px 14px;min-height:38px" data-v5-rp-launch="subagents" data-v5-launcher-tab="${esc(tabId)}">View more (${pastCount})</button>` : '';
  return `<div class="v5-rp-scroll"><div class="v5-rp-launcher"><div class="v5-rp-launch-list" role="list" aria-label="Open in panel">${actHtml}</div><div class="v5-rp-sec-hd"><span class="v5-meta">Subagents</span>${activeSubs.length ? `<span class="v5-meta">${activeSubs.length}</span>` : ''}</div><div class="v5-rp-launch-subs">${subRowsHtml}${moreHtml}</div></div></div>`;
}

function renderTerminalPane({ tabId = 'terminal', terminalState = {}, projectSlug = '', esc }) {
  const entries = Array.isArray(terminalState.entries) ? terminalState.entries : [];
  const running = Boolean(terminalState.running), cwd = String(terminalState.cwd || projectSlug || '').trim();
  const clearBtn = entries.length ? `<button type="button" class="v5-qbtn" data-v5-term-clear="${esc(tabId)}">Clear</button>` : '';
  const logHtml = entries.length
    ? entries.map(en => `<div class="v5-term-entry"><div class="v5-term-cmd"><span class="v5-term-ps">$</span><code>${esc(en.command)}</code>${en.running ? '<span class="v5-meta">running</span>' : (Number(en.exitCode || 0) !== 0 ? `<span class="v5-exc alert">exit ${Number(en.exitCode)}</span>` : '')}</div>${en.stdout ? `<pre class="v5-term-out">${renderAnsiAndFileLinksHtml(en.stdout, esc, { project: projectSlug })}</pre>` : ''}${en.stderr ? `<pre class="v5-term-err">${renderAnsiAndFileLinksHtml(en.stderr, esc, { project: projectSlug })}</pre>` : ''}</div>`).join('')
    : `<div class="v5-rp-empty">${projectSlug ? `Run a command in ${esc(projectSlug)}…` : 'Select a project to run terminal commands.'}</div>`;
  const formHtml = `<form id="v5-term-form" class="v5-term-form" data-v5-term-tab="${esc(tabId)}"><span class="v5-term-ps" aria-hidden="true">$</span><input id="v5-term-inp" class="v5-in v5-term-in" type="text" value="${esc(terminalState.cmdDraft || '')}" placeholder="${projectSlug ? 'Enter command…' : 'Open a project first'}" aria-label="Terminal command" autocomplete="off" spellcheck="false"${!projectSlug || running ? ' disabled' : ''}><button type="submit" class="v5-pbtn"${!projectSlug || running ? ' disabled' : ''}>${running ? 'Running…' : 'Run'}</button></form>`;
  return `<div class="v5-rp-subhead"><span class="v5-meta v5-trunc" title="${esc(cwd || 'Terminal')}">${esc(cwd ? `Terminal (${cwd})` : 'Terminal')}</span>${clearBtn}</div><div class="v5-rp-scroll"><div class="v5-term-log">${logHtml}</div></div>${formHtml}`;
}

export function renderRightPanelHtml({
  open = false, tab = '', tabs = null, activeTabId = '', fullscreen = false,
  subagents = [], openSubId = '', openSubTranscript = null, subTranscriptsById = null,
  fileState = {}, projectFiles = [], projectArtifacts = [], mentionedFiles = [], filesLoading = false, filesError = '', fileFilter = '', fileFindOpen = false, fileFindQuery = '', expandedDirs = null,
  changesState = {}, browserState = {}, browserStatesById = null, terminalState = {}, terminalStatesById = null, projectSlug = '', now = Date.now(), renderMd = null, esc,
}) {
  if (!open) return '';
  const { html: tabsHtml, activeTab } = renderDynamicRpTabBarHtml({ tabs, activeTabId, fallbackTab: tab, subagents, changesState, browserState, browserStatesById, esc });
  const kind = activeTab?.kind || tab || 'empty';
  let body = '';
  if (kind === 'empty') {
    body = renderEmptyLauncherPane({ tabId: activeTab?.id || 'empty:1', subagents, esc });
  } else if (kind === 'terminal') {
    body = renderTerminalPane({ tabId: activeTab?.id || 'terminal', terminalState: terminalStatesById?.get?.(activeTab?.id) || terminalState || {}, projectSlug, esc });
  } else if (kind === 'subagent') {
    const sid = activeTab?.subId || openSubId;
    const tr = subTranscriptsById?.get?.(sid) || openSubTranscript;
    body = renderSubagentsPane({ subagents, openSubId: sid, openSubTranscript: tr, now, esc });
  } else if (kind === 'subagents') {
    const fallbackSid = Array.isArray(tabs) && tabs.some(t => t.kind === 'subagent') ? '' : openSubId;
    body = renderSubagentsPane({ subagents, openSubId: fallbackSid, openSubTranscript, now, esc });
  } else if (kind === 'file') {
    body = renderFilesPane({ fileState, projectFiles, projectArtifacts, mentionedFiles, filesLoading, filesError, fileFilter, fileFindOpen, fileFindQuery, expandedDirs, projectSlug, renderMd, esc });
  } else if (kind === 'files') {
    const fsArg = Array.isArray(tabs) ? {} : fileState;
    body = renderFilesPane({ fileState: fsArg, projectFiles, projectArtifacts, mentionedFiles, filesLoading, filesError, fileFilter, fileFindOpen, fileFindQuery, expandedDirs, projectSlug, renderMd, esc });
  } else if (kind === 'changes') {
    body = renderChangesPane({ changesState, projectSlug, now, esc });
  } else {
    body = renderBrowserPane({ browserState, esc });
  }
  const fullBtn = `<button type="button" class="v5-qbtn v5-rp-x${fullscreen ? ' on' : ''}" data-v5-rpanel-full="1" aria-pressed="${Boolean(fullscreen)}" aria-label="${fullscreen ? 'Exit full screen' : 'Expand panel to full screen'}" title="${fullscreen ? 'Exit full screen' : 'Expand panel to full screen'}">${fullscreen ? RP_IC.collapse : RP_IC.expand}</button>`;
  const panelCls = `v5-rpanel${fullscreen ? ' is-fullscreen v5-rp-full' : ''}`;
  return `<div class="v5-rp-scrim" data-v5-rpanel-close="backdrop"></div><aside id="v5-rpanel" class="${panelCls}" aria-label="Inspector panel"><div class="v5-rp-resizer" data-v5-rp-resizer="1" aria-hidden="true"></div><header class="v5-rp-head">${tabsHtml}<div class="v5-rp-hacts">${fullBtn}</div></header><div class="v5-rp-body">${body}</div></aside>`;
}

export function createRightPanelController({
  api, getProjectSlug, getScopeKey, getBaseDir, getSessionTasks, getSessionSubagents, resolveStepDiff, openLightbox, onElementPicked, onQuote, onOpenInteractive, onActivateSubagent, onFilesLoaded, onRender, onToast,
}) {
  const currentSlug = () => String(getProjectSlug?.() || '').trim();
  const currentScope = () => String(getScopeKey?.() || currentSlug() || 'global').trim() || 'global';
  let open = readStoredRpOpen(), fullscreen = false, width = readStoredRpWidth(), copyTimer = 0;
  const tabStore = createDynamicTabsState(currentScope(), readStoredRpTab());
  const activeTabKind = () => tabStore.getActiveTab()?.kind || 'empty';
  const persistRpState = () => {
    try {
      globalThis.localStorage?.setItem?.(RP_OPEN_KEY, open ? '1' : '0');
      const k = activeTabKind();
      globalThis.localStorage?.setItem?.(RP_TAB_KEY, k === 'file' ? 'files' : (k === 'subagent' ? 'subagents' : k));
      tabStore.persist();
    } catch {}
  };
  let lastFilesSlug = '', filesLoading = false, filesError = '', fileFilter = '';
  const filesCache = new Map(), artifactsCache = new Map(), dirStateBySlug = new Map();
  const normArtifacts = raw => (Array.isArray(raw) ? raw : []).map(a => { const p = String(a?.path || a?.url || '').trim(), nm = String(a?.name || p.split(/[\\/]/).pop() || '').trim(); return p ? { id: Number(a?.id || 0), path: p, relPath: nm || p, name: nm || p, size: Number(a?.size || 0), ts: Number(a?.modified || a?.at || 0), kind: String(a?.kind || ''), taskTitle: String(a?.task_title || ''), source: String(a?.source || 'disk') } : null; }).filter(Boolean).sort((a, b) => (b.ts - a.ts) || (b.id - a.id));
  let lastChangesSlug = '';
  const changesState = { loading: false, error: '', isGit: false, branch: '', files: [], selectedFile: '', diff: '', diffLoading: false };
  let lastLinksSlug = '', linksLoading = false;
  const linksCache = new Map();
  const activeFileState = () => { const t = tabStore.getActiveTab(); return t?.kind === 'file' ? tabStore.getFileState(t.id) : null; };
  const activeBrowserState = () => { const t = tabStore.getActiveTab(); return t?.kind === 'browser' ? tabStore.getBrowserState(t.id) : null; };
  const activeTerminalState = () => { const t = tabStore.getActiveTab(); return t?.kind === 'terminal' ? tabStore.getTerminalState(t.id) : null; };
  const sendPickMessage = enabled => { try { globalThis.document?.getElementById?.('v5-browser-frame')?.contentWindow?.postMessage({ type: 'hive-browser-pick', enabled: Boolean(enabled) }, '*'); } catch {} };
  const runTerminalCommand = async (tabId, rawCmd) => {
    const cmd = String(rawCmd || '').trim(), slug = currentSlug();
    if (!cmd || !slug) return;
    const ts = tabStore.getTerminalState(tabId);
    if (ts.running) return;
    const entry = { id: Date.now(), command: cmd, stdout: '', stderr: '', exitCode: 0, running: true };
    ts.cmdDraft = ''; ts.running = true; ts.entries = [...ts.entries.slice(-39), entry];
    onRender?.(true);
    try {
      const r = await api(`/api/projects/${encodeURIComponent(slug)}/terminal`, { cmd, command: cmd }, 'POST');
      entry.stdout = String(r?.stdout ?? r?.output ?? '').trimEnd();
      entry.stderr = String(r?.stderr ?? r?.error ?? '').trimEnd();
      entry.exitCode = Number(r?.exit_code ?? r?.code ?? 0);
      if (r?.cwd) ts.cwd = String(r.cwd);
    } catch (err) { entry.stderr = err?.message || 'Command failed.'; entry.exitCode = 1; }
    finally { entry.running = false; ts.running = false; onRender?.(true); }
  };

  const loadProjectFiles = (force = false) => {
    const slug = currentSlug();
    if (!slug) { lastFilesSlug = ''; filesLoading = false; filesError = ''; return; }
    if (!force && filesCache.has(slug) && lastFilesSlug === slug) return;
    lastFilesSlug = slug; filesLoading = true; filesError = ''; onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/files`).then(r => {
      filesCache.set(slug, sortProjectFiles(Array.isArray(r) ? r : (Array.isArray(r?.files) ? r.files : [])));
      artifactsCache.set(slug, normArtifacts(r?.artifacts));
      if (currentSlug() !== slug) return;
      filesLoading = false; filesError = ''; onFilesLoaded?.(slug); onRender?.(true);
    }).catch(e => { if (currentSlug() === slug) { filesLoading = false; filesError = e?.message || 'Could not load project files.'; onRender?.(true); } });
  };
  const loadChanges = (force = false) => {
    const slug = currentSlug();
    if (!slug) { lastChangesSlug = ''; Object.assign(changesState, { loading: false, error: '', files: [], isGit: false, branch: '', selectedFile: '', diff: '' }); return; }
    if (!force && lastChangesSlug === slug && (changesState.files.length || changesState.loading)) return;
    lastChangesSlug = slug; changesState.loading = true; changesState.error = ''; onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/changes`).then(r => { if (currentSlug() === slug) { Object.assign(changesState, { loading: false, isGit: Boolean(r?.is_git), branch: String(r?.branch || ''), files: Array.isArray(r?.files) ? r.files : [] }); onRender?.(true); } }).catch(() => { if (currentSlug() === slug) { changesState.loading = false; changesState.error = 'Changes view unavailable right now.'; onRender?.(true); } });
  };
  const openChangeDiff = filePath => {
    const slug = currentSlug(); if (!slug || !filePath) return;
    Object.assign(changesState, { selectedFile: filePath, diff: '', diffLoading: true }); onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/changes?file=${encodeURIComponent(filePath)}`).then(r => { if (changesState.selectedFile === filePath) { changesState.diffLoading = false; changesState.diff = String(r?.diff || ''); onRender?.(true); } }).catch(() => { if (changesState.selectedFile === filePath) { changesState.diffLoading = false; changesState.diff = ''; onRender?.(true); } });
  };
  const scrollTargetLine = ln => { if (Number(ln) > 0 && typeof globalThis.document !== 'undefined') setTimeout(() => globalThis.document?.getElementById?.(`v5-code-line-${Number(ln)}`)?.scrollIntoView?.({ block: 'center', behavior: 'instant' }), 0); };
  const jumpToLine = rawVal => {
    const fs = activeFileState(), m = String(rawVal || '').trim().match(/^#?L?:?(\d+)(?:[-–]L?(\d+))?$/i);
    if (!fs || !m) return false;
    const ln = Math.max(1, +m[1]), lnEnd = m[2] ? Math.max(ln, +m[2]) : null;
    Object.assign(fs, { targetLine: ln, targetLineEnd: lnEnd, jumpSeq: (fs.jumpSeq || 0) + 1, ...(fs.data?.kind === 'markdown' || fs.data?.kind === 'html' ? { mode: 'raw' } : {}) });
    onRender?.(true); scrollTargetLine(ln); return true;
  };
  const revealFileInTree = (rawTarget, isDir = false) => {
    const slug = currentSlug(), clean = parseFileLineTarget(rawTarget).path.replace(/\\/g, '/').replace(/^(?:\.\/)+/, '').replace(/\/+$/, '');
    let rel = clean;
    if (slug && clean) {
      const base = String(getBaseDir?.(slug) || '').replace(/\\/g, '/').replace(/\/+$/, '');
      if (base && rel.toLowerCase().startsWith(`${base.toLowerCase()}/`)) rel = rel.slice(base.length + 1);
      rel = rel.replace(/^\/+/, '');
      const parts = rel.split('/').filter(Boolean), dirParts = isDir ? parts : parts.slice(0, -1);
      const dm = dirStateBySlug.get(slug) || (dirStateBySlug.set(slug, new Map()), dirStateBySlug.get(slug));
      for (let i = 0; i < dirParts.length; i++) dm.set(dirParts.slice(0, i + 1).join('/'), true);
      const walk = node => { for (const d of node.dirs) if (rel === d.path || rel.startsWith(`${d.path}/`) || (dirParts.length && d.path.startsWith(`${dirParts.join('/')}/`))) { dm.set(d.path, true); walk(d); } };
      walk(buildProjectFileTree(filesCache.get(slug) || []));
    }
    fileFilter = isDir ? rel : ''; addTab({ kind: 'files' }); loadProjectFiles(false); onRender?.(true);
  };
  const toRepoRelPath = (rawPath, slug, baseDir) => { let rel = parseFileLineTarget(rawPath).path.replace(/\\/g, '/').replace(/^(?:\.\/)+/, ''); const b = String(baseDir || getBaseDir?.(slug) || '').replace(/\\/g, '/').replace(/\/+$/, ''); if (b && rel.toLowerCase().startsWith(`${b.toLowerCase()}/`)) rel = rel.slice(b.length + 1); return rel.replace(/^\/+/, ''); };
  const fetchFileDiffText = async (slug, relPath, rawPath = relPath, baseDir = '') => {
    const qs = new URLSearchParams({ path: rawPath || relPath, diff: '1', ...(slug ? { project: slug } : {}), ...(baseDir ? { base_dir: baseDir } : {}) });
    const urls = [`/api/file-preview?${qs.toString()}`];
    if (slug && relPath) { const es = encodeURIComponent(slug), ep = encodeURIComponent(relPath); urls.push(`/api/projects/${es}/file?path=${ep}&diff=1`, `/api/projects/${es}/diff?path=${ep}`, `/api/projects/${es}/changes?file=${ep}`); }
    for (const url of urls) { try { const r = await api(url), d = String(r?.diff || r?.patch || '').trim(); if (d) return d; } catch {} }
    return '';
  };
  const loadFileDiffIntoTab = (tabId, rawPath, opts = {}) => {
    const fs = tabStore.getFileState(tabId), project = String(opts?.project || fs?.project || currentSlug() || '').trim(), baseDir = String(opts?.baseDir || getBaseDir?.(project) || '').trim(), inl = String(opts?.inlineDiff || '').trim();
    if (inl) { Object.assign(fs, { diff: inl, diffLoading: false, diffLoaded: true }); onRender?.(true); return; }
    const raw = String(rawPath || fs.path || '').trim(), rel = toRepoRelPath(raw, project, baseDir); if ((!raw && !rel) || fs.diffLoading || (!opts?.force && fs.diffLoaded)) return;
    const mySeq = fs.seq; fs.diffLoading = true; onRender?.(true);
    fetchFileDiffText(project, rel, raw, baseDir).then(d => { if (fs.seq === mySeq) { fs.diff = d; fs.diffLoading = false; fs.diffLoaded = true; onRender?.(true); } }).catch(() => { if (fs.seq === mySeq) { fs.diffLoading = false; fs.diffLoaded = true; onRender?.(true); } });
  };
  const fetchFileIntoTab = (tabId, rawPath, opts = {}) => {
    const fs = tabStore.getFileState(tabId), parsed = parseFileLineTarget(rawPath), clean = parsed.path, line = Number(opts?.line || parsed.line || 0) || null, lineEnd = Number(opts?.lineEnd || parsed.lineEnd || 0) || null, vMode = opts?.viewMode === 'diff' ? 'diff' : (opts?.viewMode === 'file' ? 'file' : (fs.viewMode || 'file')), inlDiff = String(opts?.inlineDiff || '').trim();
    if (!opts?.force && fs.data && !fs.loading && !fs.error && parseFileLineTarget(fs.path).path === clean) { fs.viewMode = vMode; if (inlDiff) { fs.diff = inlDiff; fs.diffLoaded = true; fs.diffLoading = false; } else if (vMode === 'diff' && !fs.diffLoaded) loadFileDiffIntoTab(tabId, clean, opts); if (line) Object.assign(fs, { targetLine: line, targetLineEnd: lineEnd, mode: 'raw', jumpSeq: (fs.jumpSeq || 0) + 1 }); onRender?.(true); if (line) scrollTargetLine(line); return; }
    const seq = ++fs.seq, project = String(opts?.project || currentSlug() || '').trim(), baseDir = String(opts?.baseDir || getBaseDir?.(project) || '').trim();
    Object.assign(fs, { path: clean, project, loading: true, error: '', data: null, mode: line ? 'raw' : 'rendered', viewMode: vMode, diff: inlDiff, diffLoading: false, diffLoaded: Boolean(inlDiff), copied: false, findOpen: false, findQuery: '', targetLine: line, targetLineEnd: lineEnd, jumpSeq: line ? (fs.jumpSeq || 0) + 1 : 0 });
    if (vMode === 'diff' && !inlDiff) loadFileDiffIntoTab(tabId, clean, { ...opts, project, baseDir });
    onRender?.(true);
    const qs = new URLSearchParams({ path: clean, ...(project ? { project } : {}), ...(baseDir ? { base_dir: baseDir } : {}) });
    api(`/api/file-preview?${qs.toString()}`).then(data => { if (seq !== fs.seq) return; fs.loading = false; fs.data = data?.content !== undefined ? data : (data?.file_content !== undefined ? { ...data, content: data.file_content } : data); fs.path = data?.path || clean; if (!fs.diff && data?.diff) { fs.diff = String(data.diff).trim(); fs.diffLoaded = true; } if (data?.name) tabStore.updateTabMeta(tabId, { title: data.name, fullTitle: fs.path }); onRender?.(true); if (fs.targetLine) scrollTargetLine(fs.targetLine); }).catch(err => { if (seq === fs.seq) { fs.loading = false; fs.error = err?.message || 'File not found on Hive server or connected devices.'; onRender?.(true); } });
  };
  const openFile = (rawPath, opts = {}) => { const parsed = parseFileLineTarget(rawPath), clean = parsed.path; if (!clean) return; const line = Number(opts?.line || parsed.line || 0) || null, lineEnd = Number(opts?.lineEnd || parsed.lineEnd || 0) || null; const t = tabStore.addTab({ kind: 'file', path: clean, line, lineEnd, viewMode: opts?.viewMode || 'file', inlineDiff: opts?.inlineDiff || '' }); open = true; persistRpState(); fetchFileIntoTab(t.id, clean, { ...opts, line, lineEnd }); };
  const openDiffTab = (rawPath, opts = {}) => openFile(rawPath, { ...opts, viewMode: 'diff' });
  const openSubagentTab = (subId, title = '') => {
    const clean = String(subId || '').trim(); if (!clean) return;
    tabStore.addTab({ kind: 'subagent', subId: clean, title: title || 'Subagent' });
    open = true; persistRpState(); onRender?.(true);
  };
  const loadBrowserLinks = (force = false) => {
    const slug = currentSlug(), bs = activeBrowserState();
    if (!slug) { if (bs) { bs.links = { saved: [], discovered: [] }; bs.linksLoading = false; } lastLinksSlug = ''; return; }
    if (!force && linksCache.has(slug) && lastLinksSlug === slug) { if (bs) bs.links = linksCache.get(slug); return; }
    lastLinksSlug = slug; linksLoading = true; if (bs) bs.linksLoading = true; onRender?.(true);
    api(`/api/projects/${encodeURIComponent(slug)}/links`).then(r => {
      const norm = normalizeProjectLinks(r); linksCache.set(slug, norm); linksLoading = false;
      const curBs = activeBrowserState(); if (currentSlug() === slug && curBs) { curBs.links = norm; curBs.linksLoading = false; }
      onRender?.(true);
    }).catch(() => { linksLoading = false; const curBs = activeBrowserState(); if (curBs) curBs.linksLoading = false; onRender?.(true); });
  };
  const navigateBrowser = (rawUrl, { pushHistory = true } = {}) => {
    const u = normalizeBrowserUrl(rawUrl); if (!u) return;
    if (tabStore.getActiveTab()?.kind !== 'browser') tabStore.addTab({ kind: 'browser', url: u });
    const t = tabStore.getActiveTab(), bs = tabStore.getBrowserState(t.id);
    Object.assign(bs, { url: u, draftUrl: u, pickMode: false, consoleErrors: [] });
    if (pushHistory) { const tr = bs.history.slice(0, bs.historyIdx + 1); if (tr.at(-1) !== u) { tr.push(u); bs.history = tr; bs.historyIdx = tr.length - 1; } }
    tabStore.updateTabMeta(t.id, { url: u });
    onRender?.(true);
  };
  const activateLazyForCurrent = () => {
    const t = tabStore.getActiveTab();
    if (!open || !t) return;
    if (t.kind === 'files') loadProjectFiles(false);
    else if (t.kind === 'file') { const fs = tabStore.getFileState(t.id); if (fs.path && !fs.data && !fs.loading && !fs.error) fetchFileIntoTab(t.id, fs.path); }
    else if (t.kind === 'changes') loadChanges(false);
    else if (t.kind === 'browser') loadBrowserLinks(false);
    else if (t.kind === 'subagent' && t.subId) onActivateSubagent?.(t.subId);
  };
  const setOpen = (nextOpen, nextTab = '') => {
    open = Boolean(nextOpen);
    if (!open) { fullscreen = false; tabStore.setAddMenuOpen(false); }
    if (nextTab) {
      if (RP_TABS.includes(nextTab)) tabStore.addTab({ kind: nextTab });
      else tabStore.activateTab(nextTab);
    }
    persistRpState();
    if (open) activateLazyForCurrent();
    else { const bs = activeBrowserState(); if (bs?.pickMode) { bs.pickMode = false; sendPickMessage(false); } }
    onRender?.(true);
  };
  const openEmptyTab = () => { const t = tabStore.openEmptyTab(); open = true; persistRpState(); onRender?.(true); return t; };
  const replaceTab = (tabId, spec) => { const t = tabStore.replaceTab(tabId, spec); if (t) { open = true; persistRpState(); activateLazyForCurrent(); onRender?.(true); } return t; };
  const addTab = spec => { const t = tabStore.addTab(spec); if (t) { open = true; persistRpState(); activateLazyForCurrent(); onRender?.(true); } return t; };
  const closeTab = tabId => { const ok = tabStore.closeTab(tabId); if (ok) { persistRpState(); activateLazyForCurrent(); onRender?.(true); } return ok; };
  const setFullscreen = next => { const v = Boolean(next); if (v && !open) return; if (fullscreen !== v) { fullscreen = v; onRender?.(true); } };
  const startResize = e => {
    if (!open || fullscreen || typeof window === 'undefined') return;
    e.preventDefault?.();
    const startX = Number(e.clientX || 0), startW = width;
    const onMove = mv => { const n = clampRpWidth(startW + (startX - Number(mv.clientX || 0))); if (n === width) return; width = n; globalThis.document?.querySelector?.('.v5-shell')?.style?.setProperty?.('--v5-rp-w', `${width}px`); };
    const onUp = () => { window.removeEventListener?.('pointermove', onMove); window.removeEventListener?.('pointerup', onUp); try { globalThis.localStorage?.setItem?.(RP_W_KEY, String(width)); } catch {} };
    window.addEventListener?.('pointermove', onMove); window.addEventListener?.('pointerup', onUp);
  };
  const recordConsoleError = msg => { const bs = activeBrowserState(), c = String(msg || '').trim().slice(0, 240); if (!bs || !c || bs.consoleErrors.at(-1) === c) return; bs.consoleErrors = [...bs.consoleErrors.slice(-29), c]; onRender?.(true); };
  const handleMessage = e => {
    const d = e?.data; if (!d || typeof d !== 'object') return;
    if (d.type === 'hive-console-error' || d.type === 'hive-browser-error') return recordConsoleError(d.message || d.error || '');
    if (d.type === 'hive-element-picked') {
      const el = d.element && typeof d.element === 'object' ? d.element : d, bs = activeBrowserState();
      const picked = { chip: formatPickedElementChip(el), selector: String(el.selector || '').trim(), tag: String(el.tag || el.tagName || '').trim().toLowerCase(), url: String(el.url || bs?.url || '').trim(), text: String(el.text || el.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 180) };
      if (bs) { bs.pickMode = false; sendPickMessage(false); }
      onElementPicked?.(picked); onRender?.(true);
    }
  };
  const handleAuxClick = e => {
    if (e?.button !== 1) return false;
    const wrap = e.target?.closest?.('[data-v5-rp-tab-wrap]');
    const tid = wrap?.dataset?.v5RpTabWrap || '';
    if (!tid) return false;
    e.preventDefault?.();
    return closeTab(tid);
  };
  const handleClick = async e => {
    const b = e.target?.closest?.('[data-v5-rp-toggle],[data-v5-rpanel-toggle],[data-v5-rpanel-full],[data-v5-rpanel-close],[data-v5-rp-add],[data-v5-launcher-act],[data-v5-rp-launch],[data-v5-launcher-sub],[data-v5-term-clear],[data-v5-rp-close-tab],[data-v5-rp-tab-id],[data-v5-rptab],[data-v5-dir-toggle],[data-v5-crumb-dir],[data-v5-file-reveal],[data-v5-file-browse],[data-v5-file-view],[data-v5-file-mode],[data-v5-file-copy],[data-v5-file-find-toggle],[data-v5-file-lightbox],[data-v5-open-diff],[data-v5-open-file],[data-v5-files-refresh],[data-v5-changes-refresh],[data-v5-changes-back],[data-v5-change-file],[data-v5-quote-path],[data-v5-send-console-errors],[data-v5-browser-back],[data-v5-browser-fwd],[data-v5-browser-reload],[data-v5-browser-save],[data-v5-browser-pick],[data-v5-browser-open-url],[data-v5-browser-pin-link],[data-v5-browser-rm-link]');
    if (!b) return false;
    const d = b.dataset;
    if (d.v5RpToggle || d.v5RpanelToggle) { setOpen(!open); return true; }
    if (d.v5RpanelFull) { setFullscreen(!fullscreen); return true; }
    if (d.v5RpanelClose) { if (d.v5RpanelClose === 'backdrop' && e.target !== b) return true; setOpen(false); return true; }
    if (d.v5RpAdd) { openEmptyTab(); return true; }
    if (d.v5LauncherAct || d.v5RpLaunch) {
      const act = d.v5LauncherAct || d.v5RpLaunch, tid = d.v5LauncherTab || tabStore.getActiveTabId();
      replaceTab(tid, { kind: act });
      if (act === 'files') setTimeout(() => globalThis.document?.getElementById?.('v5-files-q')?.focus?.(), 0);
      else if (act === 'terminal') setTimeout(() => globalThis.document?.getElementById?.('v5-term-inp')?.focus?.(), 0);
      else if (act === 'browser') setTimeout(() => globalThis.document?.getElementById?.('v5-browser-url')?.focus?.(), 0);
      return true;
    }
    if (d.v5LauncherSub) {
      const sid = d.v5LauncherSub, tid = d.v5LauncherTab || tabStore.getActiveTabId();
      const hit = (getSessionSubagents?.() || []).find(s => matchSubagentRef(s, sid));
      replaceTab(tid, { kind: 'subagent', subId: sid, title: cleanLabel(hit?.name || 'Subagent') });
      return true;
    }
    if (d.v5TermClear) { const ts = tabStore.getTerminalState(d.v5TermClear); if (ts) ts.entries = []; onRender?.(true); return true; }
    if (d.v5RpCloseTab) { e.stopPropagation?.(); closeTab(d.v5RpCloseTab); return true; }
    if (d.v5RpTabId) { open = true; tabStore.activateTab(d.v5RpTabId); persistRpState(); activateLazyForCurrent(); onRender?.(true); return true; }
    if (d.v5Rptab) { setOpen(true, d.v5Rptab); return true; }
    if (d.v5DirToggle !== undefined) {
      const slug = currentSlug(), dirPath = d.v5DirToggle;
      if (!dirStateBySlug.has(slug)) dirStateBySlug.set(slug, new Map());
      const dm = dirStateBySlug.get(slug), total = (filesCache.get(slug) || []).length;
      dm.set(dirPath, !(dm.has(dirPath) ? dm.get(dirPath) : (total <= 12))); onRender?.(true); return true;
    }
    if (d.v5CrumbDir) { revealFileInTree(d.v5CrumbDir, true); return true; }
    if (d.v5FileReveal) { revealFileInTree(d.v5FileReveal, false); return true; }
    if (d.v5FileBrowse) { addTab({ kind: 'files' }); loadProjectFiles(false); return true; }
    if (d.v5FileView) { const fs = activeFileState(); if (fs) { fs.viewMode = d.v5FileView === 'diff' ? 'diff' : 'file'; if (fs.viewMode === 'diff' && !fs.diffLoaded) loadFileDiffIntoTab(tabStore.getActiveTabId(), fs.path); } onRender?.(true); return true; }
    if (d.v5FileMode) { const fs = activeFileState(); if (fs) { fs.viewMode = 'file'; fs.mode = d.v5FileMode === 'raw' ? 'raw' : 'rendered'; } onRender?.(true); return true; }
    if (d.v5FileFindToggle) { const fs = activeFileState(); if (fs) { fs.findOpen = !fs.findOpen; if (!fs.findOpen) fs.findQuery = ''; } onRender?.(true); return true; }
    if (d.v5FileCopy) {
      const fs = activeFileState(), val = fs?.data?.path || fs?.path || '';
      if (val) globalThis.navigator?.clipboard?.writeText?.(val)?.catch?.(() => {});
      if (fs) { fs.copied = true; onRender?.(true); clearTimeout(copyTimer); copyTimer = setTimeout(() => { fs.copied = false; onRender?.(true); }, 1400); }
      return true;
    }
    if (d.v5FileLightbox) { const fs = activeFileState(); if (fs?.data?.raw_url) openLightbox?.(fs.data.raw_url, fs.data.name || 'Image'); return true; }
    if (d.v5OpenDiff || (d.v5OpenFile && b.classList?.contains?.('v5-step-file-btn') && STEP_EDIT_VERB_RE.test(String(b.textContent || '').trim()))) { e.preventDefault?.(); e.stopPropagation?.(); if (d.v5KeepOverlay !== '1') onOpenInteractive?.(); openDiffTab(d.v5OpenDiff || d.v5OpenFile, { inlineDiff: d.v5DiffStep ? (resolveStepDiff?.(d.v5DiffStep) || '') : '' }); return true; }
    if (d.v5OpenFile) { e.preventDefault?.(); e.stopPropagation?.(); if (d.v5KeepOverlay !== '1') onOpenInteractive?.(); openFile(d.v5OpenFile, { viewMode: 'file' }); return true; }
    if (d.v5FilesRefresh) { loadProjectFiles(true); return true; }
    if (d.v5ChangesRefresh) { loadChanges(true); return true; }
    if (d.v5ChangesBack) { changesState.selectedFile = ''; changesState.diff = ''; onRender?.(true); return true; }
    if (d.v5ChangeFile) { if (d.v5ChangeGit === '1') openChangeDiff(d.v5ChangeFile); else openFile(d.v5ChangeFile); return true; }
    if (d.v5QuotePath) {
      const ln = Number(d.v5QuoteLine || 0), txt = String(d.v5QuoteText || '').trim();
      const snippet = ln > 0 ? `> \`${d.v5QuotePath}:${ln}\`${txt ? ` ${txt}` : ''}` : `> \`${d.v5QuotePath}\``;
      if (!onQuote?.(snippet)) globalThis.navigator?.clipboard?.writeText?.(snippet)?.catch?.(() => {});
      return true;
    }
    const bs = activeBrowserState();
    if (d.v5SendConsoleErrors && bs) {
      const errs = bs.consoleErrors; if (!errs.length) return true;
      const snippet = `> Console errors from \`${bs.url || 'browser preview'}\`\n${errs.slice(0, 12).map(x => `- ${x}`).join('\n')}`;
      bs.consoleErrors = [];
      if (!onQuote?.(snippet)) globalThis.navigator?.clipboard?.writeText?.(snippet)?.catch?.(() => {});
      onRender?.(true); return true;
    }
    if (d.v5BrowserBack && bs && bs.historyIdx > 0) { bs.historyIdx -= 1; navigateBrowser(bs.history[bs.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserFwd && bs && bs.historyIdx < bs.history.length - 1) { bs.historyIdx += 1; navigateBrowser(bs.history[bs.historyIdx], { pushHistory: false }); return true; }
    if (d.v5BrowserReload && bs?.url) { bs.consoleErrors = []; bs.reloadSeq += 1; onRender?.(true); return true; }
    if (d.v5BrowserPick && bs?.url) { bs.pickMode = !bs.pickMode; sendPickMessage(bs.pickMode); onRender?.(true); return true; }
    if (d.v5BrowserOpenUrl) { onOpenInteractive?.(); setOpen(true, 'browser'); navigateBrowser(d.v5BrowserOpenUrl); return true; }
    if (d.v5BrowserSave || d.v5BrowserPinLink) {
      const slug = currentSlug(), targetUrl = d.v5BrowserPinLink || bs?.url;
      if (!slug || !targetUrl) return true;
      try { await api(`/api/projects/${encodeURIComponent(slug)}/links`, { url: targetUrl, title: d.v5BrowserPinTitle || '' }, 'POST'); loadBrowserLinks(true); }
      catch (err) { onToast?.({ title: 'Could not save link', detail: err?.message || 'Request failed' }); }
      return true;
    }
    if (d.v5BrowserRmLink) {
      const slug = currentSlug(), lid = String(d.v5BrowserRmId || '').trim(); if (!slug) return true;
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
    if (e.target?.id === 'v5-file-find-inp') { const fs = activeFileState(); if (fs) fs.findQuery = e.target.value; onRender?.(true); return true; }
    if (e.target?.id === 'v5-browser-url') { const bs = activeBrowserState(); if (bs) bs.draftUrl = e.target.value; return true; }
    if (e.target?.id === 'v5-term-inp') { const ts = activeTerminalState(); if (ts) ts.cmdDraft = e.target.value; return true; }
    return false;
  };
  const handleSubmit = e => {
    if (e.target?.id === 'v5-file-line-form') { e.preventDefault(); jumpToLine(e.target.querySelector?.('#v5-file-line-inp')?.value); return true; }
    if (e.target?.id === 'v5-browser-form') { e.preventDefault(); navigateBrowser(e.target.querySelector?.('#v5-browser-url')?.value || activeBrowserState()?.draftUrl); return true; }
    if (e.target?.id === 'v5-term-form') { e.preventDefault(); const tid = e.target.dataset?.v5TermTab || tabStore.getActiveTabId(); runTerminalCommand(tid, e.target.querySelector?.('#v5-term-inp')?.value ?? activeTerminalState()?.cmdDraft ?? ''); return true; }
    return false;
  };
  const syncProject = (slug, scope = '') => { const s = String(slug || '').trim(), ch = tabStore.switchScope(scope || s || 'global'); if (ch || s !== lastFilesSlug) { fileFilter = ''; filesError = ''; filesLoading = false; } if (s !== lastChangesSlug) { Object.assign(changesState, { loading: false, error: '', isGit: false, branch: '', files: [], selectedFile: '', diff: '', diffLoading: false }); if (s) loadChanges(true); else lastChangesSlug = ''; } if (!open || !s) { if (ch) onRender?.(true); return; } activateLazyForCurrent(); if (ch) onRender?.(true); };
  return {
    isOpen: () => open, isFullscreen: () => fullscreen, getTab: () => activeTabKind(), getActiveTabId: () => tabStore.getActiveTabId(),
    getTabs: () => tabStore.getTabs(), getWidth: () => width, setOpen, setFullscreen, startResize,
    openEmptyTab, replaceTab, addTab, closeTab, openFile, openDiffTab, openSubagentTab, navigateBrowser, syncProject, jumpToLine, revealFileInTree,
    ensureProjectFiles: () => loadProjectFiles(false), getProjectFiles: () => filesCache.get(currentSlug()) || [], getProjectArtifacts: () => artifactsCache.get(currentSlug()) || [], isFilesLoading: () => filesLoading,
    getMentionedFiles: () => extractSessionMentionedFiles(getSessionTasks?.() || [], getSessionSubagents?.() || []),
    handleClick, handleAuxClick, handleInput, handleSubmit, handleMessage,
    getRenderProps: () => {
      const slug = currentSlug(), curFs = activeFileState() || {}, curBs = activeBrowserState() || { url: '', draftUrl: '', pickMode: false, history: [], historyIdx: -1, reloadSeq: 0, links: { saved: [], discovered: [] }, linksLoading: false, consoleErrors: [] }, curTs = activeTerminalState() || { cmdDraft: '', running: false, entries: [], cwd: '' }, browserStatesById = new Map(), terminalStatesById = new Map();
      for (const t of tabStore.getTabs()) { if (t.kind === 'browser') browserStatesById.set(t.id, tabStore.getBrowserState(t.id)); if (t.kind === 'terminal') terminalStatesById.set(t.id, tabStore.getTerminalState(t.id)); }
      return { open, tab: activeTabKind(), tabs: tabStore.getTabs(), activeTabId: tabStore.getActiveTabId(), fullscreen, width, fileState: { ...curFs }, projectFiles: filesCache.get(slug) || [], projectArtifacts: artifactsCache.get(slug) || [], mentionedFiles: extractSessionMentionedFiles(getSessionTasks?.() || [], getSessionSubagents?.() || []), filesLoading, filesError, fileFilter, fileFindOpen: Boolean(curFs.findOpen), fileFindQuery: String(curFs.findQuery || ''), expandedDirs: dirStateBySlug.get(slug) || new Map(), changesState: { ...changesState }, browserState: { ...curBs, links: linksCache.get(slug) || curBs.links, linksLoading }, browserStatesById, terminalState: { ...curTs }, terminalStatesById, projectSlug: slug };
    },
  };
}

const CHEV_DOWN = ico('<polyline points="6 9 12 15 18 9"/>', 13, 1.8);
const BACK_ARROW = ico('<line x1="19" y1="12" x2="5" y2="12"/><polyline points="12 19 5 12 12 5"/>', 16, 1.85);
const IC = {
  home: ico('<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5.5v-6.5h-5V21H4a1 1 0 0 1-1-1z"/>', 15, 1.7),
  addons: ico('<path d="M12 2 2 7l10 5 10-5-10-5z"/><path d="M2 17l10 5 10-5"/><path d="M2 12l10 5 10-5"/>', 15, 1.7),
  panel: ico('<rect x="3" y="3" width="18" height="18" rx="2"/><line x1="15" y1="3" x2="15" y2="21"/>', 16, 1.75),
  gear: ico('<circle cx="12" cy="12" r="3"/><path d="M12 2v3m0 14v3M4.9 4.9l2.1 2.1m10 10 2.1 2.1M2 12h3m14 0h3M4.9 19.1 7 17m10-10 2.1-2.1"/>', 15, 1.7),
  send: ico('<line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/>', 15, 1.9),
  cloud: ico('<path d="M17.5 19H9a5 5 0 1 1 .9-9.9A6 6 0 0 1 21 11a4.5 4.5 0 0 1-3.5 8z"/>', 12, 1.8),
  laptop: ico('<rect x="3" y="4" width="18" height="12" rx="2"/><line x1="2" y1="20" x2="22" y2="20"/>', 12, 1.8),
};
const fmtDay = now => { try { return new Date(now || Date.now()).toLocaleDateString(undefined, { weekday: 'long', month: 'short', day: 'numeric' }); } catch { return 'Today'; } };
const v5Tabs = (items, cur, attr, esc) => `<div class="v5-tabs" role="tablist">${items.map(([id, lbl]) => `<button type="button" class="v5-tbtn${cur === id ? ' on' : ''}" ${attr}="${esc(id)}">${esc(lbl)}</button>`).join('')}</div>`;
const v5FilterTabs = (items, cur, attr, esc, unreadDone = 0) => `<div class="v5-filter-tabs" role="tablist">${items.map(([id, lbl], i) => {
  const m = String(lbl).match(/^(.*?)\s+(\d+)$/), name = m ? m[1] : String(lbl), cnt = m ? m[2] : '';
  if (id === 'done') {
    const u = Math.max(Number(unreadDone) || 0, cnt !== '' ? Number(cnt) || 0 : 0);
    return `<button type="button" class="v5-fbtn${cur === id ? ' on' : ''}" ${attr}="${esc(id)}" title="${esc(`${name} (⌘${i + 1} or Alt+${i + 1})`)}"><span>${esc(name)}</span>${u > 0 ? `<span class="v5-fbtn-unread" aria-label="${u} unread">${u}</span>` : ''}</button>`;
  }
  return `<button type="button" class="v5-fbtn${cur === id ? ' on' : ''}" ${attr}="${esc(id)}" title="${esc(`${name} (⌘${i + 1} or Alt+${i + 1})`)}"><span>${esc(name)}</span>${cnt !== '' ? `<span class="v5-fbtn-cnt">${esc(cnt)}</span>` : ''}</button>`;
}).join('')}</div>`;
const v5Row = (title, right, attrs, esc, cls = 'v5-srow', lead = '', tip = '') => `<button type="button" class="${cls}" ${attrs} title="${esc(tip || title)}">${lead}<span class="v5-trunc">${esc(cleanLabel(title))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${right}<span class="v5-chev">${CHEV}</span></span></button>`;

let v5KnowledgeSettingsActive = false;
if (typeof globalThis !== 'undefined' && !globalThis.__hiveV5SettingsTab) globalThis.__hiveV5SettingsTab = t => { v5KnowledgeSettingsActive = t === 'knowledge'; globalThis.setSettingsTab?.(t || 'general'); };
const renderKnowledgeViewHtml = ({ views = [], ui = {}, now = Date.now(), esc }) => {
  const v = views.find(x => x.id === ui.viewId) || views[0], q = (ui.viewQuery || '').trim().toLowerCase(), lens = ui.viewLens === 'table' ? 'table' : 'list', items = (v?.items || []).filter(o => !q || `${o.title || ''} ${o.summary || ''} ${o.scope || ''}`.toLowerCase().includes(q));
  const list = !items.length ? '<div class="v5-flat-empty"><span class="v5-muted">No items in this view yet.</span></div>' : lens === 'table' ? `<div class="v5-flat-list" style="overflow-x:auto"><table class="v5-tbl"><thead><tr><th>Title</th><th>Kind</th><th>Updated</th></tr></thead><tbody>${items.slice(0, 60).map(o => `<tr data-v5-exp="o:${o.id}"><td>${esc(cleanLabel(o.title || o.kind))}</td><td style="color:var(--muted)">${esc(prettySlug(o.kind))}</td><td class="v5-meta">${esc(agoShort(now, o.updated))}</td></tr>`).join('')}</tbody></table></div>` : `<div class="v5-flat-list">${items.slice(0, 60).map(o => v5Row(o.title || o.kind, `<span class="v5-meta">${esc(o.scope || agoShort(now, o.updated))}</span>`, `data-v5-exp="o:${o.id}"`, esc) + (ui.expKey === `o:${o.id}` ? `<div class="v5-exp">${esc(o.data?.text || o.summary || JSON.stringify(o.data || {}, null, 2))}</div>` : '')).join('')}</div>`;
  return `${views.length ? `<div class="v5-view-tabs">${v5Tabs(views.map(x => [x.id, `${x.label} (${x.items.length})`]), v?.id || '', 'data-v5-view', esc)}</div>` : ''}<div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div class="v5-acts"><h1 class="v5-h1">${esc(v?.label || 'Knowledge')}</h1><span class="v5-meta">${items.length}</span></div><div class="v5-acts"><input id="v5-view-q" class="v5-in" type="search" value="${esc(ui.viewQuery || '')}" placeholder="Filter ${esc((v?.label || '').toLowerCase())}…" aria-label="Filter view">${v5Tabs([['list', 'List'], ['table', 'Table']], lens, 'data-v5-vlens', esc)}<button type="button" class="v5-qbtn" data-v5-add-obj="1">+ New</button></div></div>${ui.addingObj ? `<form id="v5-add-obj-form" class="v5-acts" style="margin-bottom:14px;width:100%"><input id="v5-add-obj-inp" class="v5-in" style="flex:1" type="text" placeholder="Add to ${esc(v?.label || 'Knowledge')}…" aria-label="New view item"><button type="submit" class="v5-pbtn">Create item</button></form>` : ''}${list}`;
};
const decorateSettingsBodyWithKnowledge = (html, { isKnowledge, knowledgeHtml }) => {
  const kBtn = `<button type="button" class="snav-item${isKnowledge ? ' on' : ''}" data-v5-settings-tab="knowledge" onclick="window.__hiveV5SettingsTab?.('knowledge')">Knowledge</button>`;
  if (!html?.includes('settings-nav')) return `<div class="settings-shell"><nav class="settings-nav" aria-label="Settings sections">${kBtn}</nav><div class="settings-pane">${isKnowledge ? knowledgeHtml : (html || '')}</div></div>`;
  const out = isKnowledge ? html.replace(/class="snav-item on"/g, 'class="snav-item"').replace(/onclick="setSettingsTab\(/g, 'onclick="window.__hiveV5SettingsTab?.(\'\');setSettingsTab(').replace(/<div class="settings-pane">[\s\S]*$/, `<div class="settings-pane">${knowledgeHtml}</div></div>`) : html;
  const ai = out.indexOf("setSettingsTab('advanced')"), bs = ai > 0 ? out.lastIndexOf('<button type="button" class="snav-item', ai) : out.indexOf('</nav>');
  return !out.includes('data-v5-settings-tab="knowledge"') && bs >= 0 ? `${out.slice(0, bs)}${kBtn}${out.slice(bs)}` : out;
};

export function renderCalmRailShellHtml({
  state, ui, projects, views, market,
  folderProjects = null, standaloneSessions = null, rightPanel = null, renderMd = null,
  taskOutcomeHtml = '', settingsBodyHtml = '', approvalBannerHtml = '',
  agentSubagents = [], openSubTranscript = null, subTranscriptsById = null,
  sessFollowUps = [], sessQuotes = [], sessElements = [], sessAttachments = [], sessMentions = [], sessDraft = '',
  taskErrorRecoveryHtml = '', orchestratorLogsHtml = '',
  overlayOutcomeHtml = null, overlayApprovalHtml = '', overlayErrorRecoveryHtml = '',
  overlayFollowUps = null, overlayQuotes = null, overlayElements = null, overlayAttachments = null, overlayMentions = null, overlayDraft = null, unreadNav = null,
  taskChoicesChip = null, expandedThreads = null, collapsedThreads = null,
  promptTimeline = null, promptTimelineLoading = false, promptTimelineLoadingOlder = false, expandedTraces = null, expandedSteps = null, expandedReplies = null, traceCache = null, sessionLogsRows = [], optimisticPrompts = [],
  homeAttachments = [], homeMentions = [], homeDraft = '', leadAttachments = [], leadMentions = [], leadDraft = '', quickOpenHtml = '', esc,
}) {
  const now = state?.now || Date.now(), tasks = state?.tasks || [], aps = state?.approvals || [], apps = state?.apps || [], alwaysOn = state?.always_on_agents || [], regProjs = state?.projects || [];
  const waitT = tasks.filter(t => t && !isBg(t) && !isSub(t, regProjs) && (t.assignee !== 'owner' ? isTaskOwnerWaiting(t) : isUnblockedOwnerTask(t)));
  const fProjects = folderProjects ?? deriveFolderProjects(state), sSessions = standaloneSessions ?? deriveStandaloneSessions(state);
  const railTab = ui.railTab === 'sessions' ? 'sessions' : 'projects';
  const nodeOn = n => (typeof n?.online === 'boolean' ? n.online : (now - Number(n?.seen || 0)) < 90000);
  const vmConnected = Boolean((state?.nodes || []).some(n => String(n?.kind || '').toLowerCase() === 'vm' && nodeOn(n)));
  const allAgents = deriveProjectAgents(tasks, regProjs, tasks);
  const homeCtx = { allTasks: tasks, projects: regProjs };
  const workCnt = allAgents.reduce((n, a) => n + filterVisibleSessionTasks(a.tasks, homeCtx).filter(t => isTaskInProgress(t, homeCtx)).length, 0);
  const waitCnt = waitT.length + aps.length + allAgents.reduce((n, a) => n + (Number(a.subOwnerWaiting) || 0), 0);
  const reqProjSlug = canonicalProjectSlug(ui.projectSlug, regProjs), hasOverlay = Number(ui.overlayTaskId || 0) > 0;
  let leadInfo = null;
  const resolvedAgent = ui.route === 'agent'
    ? (allAgents.find(a => a.key === ui.agentKey) || (ui.agentRepId ? allAgents.find(a => a.tasks.some(x => +x.id === +ui.agentRepId)) : null) || (isNamedProject(reqProjSlug) ? (leadInfo = deriveProjectLead(reqProjSlug, state, agentSubagents, { preferredAgentKey: ui.agentKey }), leadInfo.leadAgent) : null))
    : (ui.route === 'task' && ui.taskId ? (() => { const curT = tasks.find(x => +x.id === +ui.taskId); return curT ? allAgents.find(a => a.key === sessionGroupKey(curT)) || null : null; })() : null);
  const activeProjSlug = resolvedAgent ? resolvedAgent.projectSlug : reqProjSlug, activeAgentKey = resolvedAgent?.key || ui.agentKey || '';

  const pBtn = p => {
    const actCnt = Number(p.working || 0), sm = sidebarRowMeta({ waiting: Number(p.waiting || 0), unreadDone: Number(p.unreadDone || 0) });
    const pLead = isNamedProject(p.slug) ? deriveProjectLead(p.slug, state, [], { preferredAgentKey: activeProjSlug === p.slug ? activeAgentKey : '' }).leadAgent : null;
    const pRt = sessionRuntimeStatus(isNamedProject(p.slug) ? (pLead?.rep || null) : p.rep, (isNamedProject(p.slug) ? (pLead?.tasks || []) : (p.tasks || [])).filter(t => t.assignee !== 'owner'), { vmConnected, defaultNodes: p.defaultNodes });
    const tipParts = [pRt.location || '', p.unreadDone > 0 ? `${p.unreadDone} unread` : '', actCnt > 0 ? `${actCnt} running` : ''].filter(Boolean);
    const locIco = `<span class="v5-rail-loc" aria-hidden="true">${pRt.isCloud ? IC.cloud : IC.laptop}</span>`;
    return `<button type="button" class="v5-rbtn${['project', 'agent', 'task'].includes(ui.route) && activeProjSlug === p.slug ? ' on' : ''}" data-v5-proj="${esc(p.slug)}" title="${esc(tipParts.length ? `${p.label} (${tipParts.join(', ')})` : p.label)}"><span class="v5-trunc">${esc(p.label)}</span>${locIco}${sm.text !== '' ? `<span class="v5-meta${sm.metaCls}">${esc(sm.text)}</span>` : ''}</button>`;
  };
  const sBtn = s => {
    const sm = sidebarRowMeta({ waiting: s.waiting, unreadDone: s.unreadDone, hasError: s.hasError }), sRt = sessionRuntimeStatus(s.rep, s.tasks, { vmConnected });
    const tipParts = [sRt.location || '', s.unreadDone > 0 ? `${s.unreadDone} unread` : '', s.working > 0 ? `${s.working} running` : ''].filter(Boolean);
    const isOn = ['agent', 'task'].includes(ui.route) && activeAgentKey === s.key;
    const locIco = `<span class="v5-rail-loc" aria-hidden="true">${sRt.isCloud ? IC.cloud : IC.laptop}</span>`;
    return `<button type="button" class="v5-rbtn${isOn ? ' on' : ''}" data-v5-session="${esc(s.key)}" data-v5-session-task="${s.rep?.id || 0}" title="${esc(tipParts.length ? `${s.title} (${tipParts.join(', ')})` : s.title)}"><span class="v5-trunc">${esc(s.title)}</span>${locIco}${sm.text ? `<span class="v5-meta${sm.metaCls}">${esc(sm.text)}</span>` : ''}</button>`;
  };
  const primP = fProjects.slice(0, 6), quietP = fProjects.slice(6), primS = sSessions.slice(0, 10), quietS = sSessions.slice(10);
  const listHtml = railTab === 'projects'
    ? (fProjects.length ? `${primP.map(pBtn).join('')}${quietP.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide quieter projects' : `Show ${quietP.length} more`}</span></button>${ui.showQuiet ? quietP.map(pBtn).join('') : ''}` : ''}` : '<div class="v5-rgrp-hd">No folder projects yet</div>')
    : (sSessions.length ? `${primS.map(sBtn).join('')}${quietS.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide older sessions' : `Show ${quietS.length} more`}</span></button>${ui.showQuiet ? quietS.map(sBtn).join('') : ''}` : ''}` : '<div class="v5-rgrp-hd">No standalone sessions yet</div>');
  const railCtxHtml = `<div class="v5-rail-groups"><div class="v5-tabs v5-rail-seg" role="tablist" aria-label="Sidebar list"><button type="button" class="v5-tbtn${railTab === 'projects' ? ' on' : ''}" data-v5-railtab="projects">Projects</button><button type="button" class="v5-tbtn${railTab === 'sessions' ? ' on' : ''}" data-v5-railtab="sessions">Sessions</button></div><div class="v5-col">${listHtml}</div></div>`;
  const rail = `<aside id="v5-rail" class="v5-rail" aria-label="Workspace navigation"><div class="v5-flex-sb" style="padding:2px 6px"><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" data-v5-cmd="1" title="Search Hive"><span class="v5-kbd-hint">⌘K</span></button></div><nav class="v5-col" aria-label="Primary views"><button type="button" class="v5-rbtn${ui.route === 'home' ? ' on' : ''}" data-v5-route="home">${IC.home}<span>Home</span>${waitCnt ? `<span class="v5-meta">${waitCnt}</span>` : ''}</button><button type="button" class="v5-rbtn${ui.route === 'addons' ? ' on' : ''}" data-v5-route="addons">${IC.addons}<span>Add-ons</span>${apps.length ? `<span class="v5-meta">${apps.length}</span>` : ''}</button></nav>${railCtxHtml}<div class="v5-foot v5-col"><button type="button" class="v5-rbtn" data-v5-settings="1">${IC.gear}<span>Settings</span><span class="v5-meta v5-kbd-hint">⌘,</span></button></div></aside>`;

  const taskCtxFor = (subs = []) => ({ allTasks: tasks, subagents: subs, projects: regProjs });
  const taskRightMeta = (t, ctx) => {
    if (t.status === 'needs') return `<span class="v5-exc${isNeedsError(t) ? ' alert' : ''}">${isNeedsError(t) ? 'Attention' : 'Waiting'}</span>`;
    if (t.assignee === 'owner' && isUnblockedOwnerTask(t)) return '<span class="v5-meta">Waiting</span>';
    if (isTaskInProgress(t, ctx)) return isSubagentBackedWorking(t, ctx) ? `<span class="v5-meta">${esc(waitingBlockerLabel(t, ctx))}</span>` : (formatTaskDurationCompact(t, now, ctx) ? `<span class="v5-meta v5-dur" data-v5-duration="1">${esc(formatTaskDurationCompact(t, now, ctx))}</span>` : '<span class="v5-tl-run-lbl">Running</span>');
    if (t.status === 'waiting_on') return `<span class="v5-meta">${esc(waitingBlockerLabel(t, ctx))}</span>`;
    if (t.status === 'open' || t.status === 'queued' || t.status === 'working') { const d = formatTaskDurationCompact(t, now, ctx); return d ? `<span class="v5-meta v5-dur" data-v5-duration="1">${esc(d)}</span>` : '<span class="v5-meta">Queued</span>'; }
    return (t.status === 'idle' && !isTaskDone(t)) ? '<span class="v5-meta">Paused</span>' : `<span class="v5-meta">${esc(agoShort(now, t.updated))}</span>`;
  };
  const taskRowHtml = (t, { ctx = null, threadBtnHtml = '', isChild = false } = {}) => {
    const isDoneRow = isTaskDone(t), isUnread = isTaskUnreadDone(t), isRead = isDoneRow && !isUnread;
    const readBtn = isDoneRow ? `<button type="button" class="v5-row-read-btn" data-v5-toggle-read="${t.id}" data-v5-task-unread="${isUnread ? '1' : '0'}" title="${isUnread ? 'Mark as read' : 'Mark as unread'}" aria-label="${isUnread ? 'Mark task as read' : 'Mark task as unread'}">${isUnread ? 'Mark read' : 'Mark unread'}</button>` : '';
    const moreBtn = isDoneRow ? `<button type="button" class="v5-row-more-btn" data-v5-task-menu="${t.id}" data-v5-task-unread="${isUnread ? '1' : '0'}" title="More actions" aria-label="Task actions">•••</button>` : '';
    const cls = `v5-srow${isRead ? ' is-read' : ''}${isChild ? ' v5-thread-child' : ''}`;
    const title = t.title || t.session_title || 'Task';
    const endHtml = `${threadBtnHtml}<span class="v5-row-rest-meta">${taskRightMeta(t, ctx)}</span>${isDoneRow ? `<span class="v5-row-hover-acts">${readBtn}${moreBtn}</span>` : ''}`;
    return `<div class="${cls}" data-v5-task-row="${t.id}" data-v5-task-done="${isDoneRow ? '1' : '0'}" data-v5-task-unread="${isUnread ? '1' : '0'}"><button type="button" class="v5-srow-hit${isRead ? ' is-read' : ''}" data-v5-task="${t.id}" title="${esc(title)}"><span class="v5-trunc">${esc(cleanLabel(title))}</span></button><span class="v5-row-end">${endHtml}</span></div>`;
  };
  const renderSessComposer = ({ active = true, fus = sessFollowUps, qs = sessQuotes, els = sessElements, atts = sessAttachments, mentions = sessMentions, draft = sessDraft, associatedTask = null, scopeKey = '', choicesChip = null, dockClean = true } = {}) => {
    const ph = choicesChip?.label ? 'Add an optional note or question…' : (associatedTask ? 'Follow up on this task…' : 'Message this agent…');
    const formHtml = renderInlineComposerHtml({ formId: active ? 'v5-session-composer' : '', formDataAttr: active ? '' : 'data-v5-bg-comp="1"', formClass: 'v5-sess-comp', formExtraAttrs: associatedTask?.id ? ` data-v5-assoc-task="${associatedTask.id}"` : '', inputId: active ? 'v5-session-inp' : '', target: 'session', scopeKey: associatedTask?.id ? `task:${associatedTask.id}` : scopeKey, placeholder: ph, sendLabel: 'Send message', sendPrimary: true, sendIconHtml: IC.send, draft, atts, fus, qs, els, mentions, choicesChip, cleanLabel, esc });
    return `<div class="v5-composer-dock${dockClean ? ' v5-dock-clean' : ''}"${active ? '' : ' aria-hidden="true"'}><div class="v5-composer-dock-in">${formHtml}</div></div>`;
  };
  const renderTaskDetailBody = (t, { aprHtml, outHtml, errRecHtml }) => {
    if (!t && !aprHtml && !outHtml) return '<div class="v5-pad"><span class="v5-muted">Task not found.</span></div>';
    if (!t) return `${aprHtml}${outHtml}`;
    let rendered = outHtml;
    if (t.status === 'needs' && !(hasStructuredReviewFields(t.clarify) || outHtml.includes('id="structured-review"')) && !(aprHtml || t.has_pending_approval) && isNeedsError(t) && !rendered.includes('switchTaskProvider') && !rendered.includes('data-v5-task-resume')) {
      rendered += `<section class="v5-card v5-pad" style="margin-top:12px" aria-label="Recovery actions">${errRecHtml || `<div class="v5-acts" style="margin-top:10px"><button type="button" class="v5-pbtn" data-primary="1" data-v5-task-resume="${t.id}">Resume task</button></div>`}</section>`;
    }
    return `${aprHtml}${rendered}`;
  };
  const rpOpen = Boolean(rightPanel?.open);
  const rpToggleBtn = (waitSubCnt = 0) => `<button type="button" class="v5-rp-toggle-btn${rpOpen ? ' on' : ''}" data-v5-rp-toggle="1" data-v5-rpanel-toggle="1" aria-pressed="${rpOpen}" aria-label="${rpOpen ? 'Hide right panel' : 'Toggle right panel'}" title="${rpOpen ? 'Hide right panel (⌘\\)' : 'Toggle right panel (⌘\\)'}">${IC.panel}${waitSubCnt > 0 ? '<span class="v5-rp-alert-dot" aria-hidden="true"></span>' : ''}</button>`;
  const taskLimit = Number(ui.taskLimit) > 0 ? Number(ui.taskLimit) : 60;
  const moreTasksBtn = rem => rem > 0 ? `<button type="button" class="v5-srow" data-v5-more-tasks="1" style="color:var(--honey);font-size:var(--t-meta);font-weight:500">Show ${rem} more</button>` : '';
  const renderStartComposer = ({ slug = '', label = 'General', draft = leadDraft, atts = leadAttachments, mentions = leadMentions } = {}) => `<div class="v5-composer-dock v5-dock-clean"><div class="v5-composer-dock-in">${renderInlineComposerHtml({ formId: 'v5-lead-start-composer', formClass: 'v5-sess-comp', formExtraAttrs: ` data-v5-proj-slug="${esc(slug)}"`, inputId: 'v5-lead-start-inp', target: 'lead', placeholder: isNamedProject(slug) ? `Message ${label} lead agent…` : `Start a new session in ${label}…`, sendLabel: 'Send message', sendPrimary: true, sendIconHtml: IC.send, draft, atts, mentions, cleanLabel, esc })}</div></div>`;

  let main = '', panelSubagents = sortSessionSubagents(agentSubagents);
  if (ui.route === 'home') {
    const waitSessionKeys = new Set(waitT.filter(t => t.assignee !== 'owner').map(t => sessionGroupKey(t))), subWaitSessions = [], seenSubWaitKeys = new Set();
    for (const a of allAgents) {
      if (!a || !(a.subOwnerWaiting > 0) || seenSubWaitKeys.has(a.key) || waitSessionKeys.has(a.key)) continue;
      seenSubWaitKeys.add(a.key); subWaitSessions.push(a);
    }
    const waitFeed = [
      ...aps.map(a => ({ id: a.id, tid: +a.task_id || 0, title: a.summary || a.task_title || a.target_app || 'Approval needed', alert: false, meta: 'Approval' })),
      ...waitT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, alert: isNeedsError(t), meta: isNeedsError(t) ? 'Attention' : 'Waiting' })),
      ...subWaitSessions.map(a => ({ id: a.rep?.id || a.key, tid: 0, title: a.title || a.rep?.session_title || a.rep?.title || 'Session', alert: false, meta: `${a.subOwnerWaiting} ${a.subOwnerWaiting === 1 ? 'subagent waiting' : 'subagents waiting'}`, subAgentKey: a.key, subTaskId: a.rep?.id || 0, subId: a.waitingSubagentIds?.[0] || '' })),
    ];
    const waitRows = waitFeed.map(it => {
      const attrs = it.subAgentKey
        ? `data-v5-open-sub-task="${it.subTaskId}" data-v5-open-sub-agent="${esc(it.subAgentKey)}" data-v5-open-sub-id="${esc(it.subId)}"`
        : (it.tid ? `data-v5-task="${it.tid}"` : `data-v5-apr="${esc(it.id)}"`);
      return v5Row(it.title, `<span class="v5-exc${it.alert ? ' alert' : ''}">${esc(it.meta)}</span>`, attrs, esc, 'v5-srow');
    }).join('');
    const waitSecHtml = waitFeed.length ? `<section><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Waiting on you</h2><span class="v5-meta v5-accent">${waitFeed.length}</span></div><div class="v5-flat-list">${waitRows}</div></section>` : '';
    const reviewT = tasks.filter(t => t && isTaskUnreadDone(t) && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner').sort((a, b) => (+(b.updated || b.at || 0) - +(a.updated || a.at || 0)) || (+b.id - +a.id));
    const reviewCap = 6, showAllRev = Boolean(ui.showAllReview), visReview = showAllRev ? reviewT : reviewT.slice(0, reviewCap);
    const reviewRows = visReview.map(t => {
      const sl = canonicalProjectSlug(t.project, regProjs), pm = regProjs.find(p => String(p?.slug || '').toLowerCase() === sl.toLowerCase()) || projects.find(p => p.slug === sl);
      const meta = [projectDisplayLabel(sl, pm), agoShort(now, t.updated || t.at)].filter(Boolean).join(', ');
      return v5Row(t.title || t.session_title || 'Task', `<span class="v5-meta">${esc(meta)}</span>`, `data-v5-task="${t.id}"`, esc, 'v5-srow');
    }).join('');
    const moreRevBtn = reviewT.length > reviewCap ? `<button type="button" class="v5-flat-row v5-flat-more" data-v5-more-review="1">${showAllRev ? 'Show fewer' : `Show all ${reviewT.length}`}</button>` : '';
    const reviewSecHtml = reviewT.length ? `<section${waitFeed.length ? ' style="margin-top:24px"' : ''}><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Ready to review</h2><div class="v5-acts">${reviewT.length >= 2 ? '<button type="button" class="v5-ghost-link" data-v5-mark-all-read="all">Mark all read</button>' : ''}<span class="v5-meta v5-good">${reviewT.length}</span></div></div><div class="v5-flat-list">${reviewRows}${moreRevBtn}</div></section>` : '';
    const homeCompHtml = renderInlineComposerHtml({
      formId: 'v5-home-composer', formClass: 'v5-comp',
      inputId: 'v5-compose-inp', target: 'home', placeholder: 'Ask or delegate anything…', sendLabel: 'Send request', sendPrimary: false, sendIconHtml: IC.send,
      draft: homeDraft, atts: homeAttachments, mentions: homeMentions, cleanLabel, esc,
    });
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">${esc(fmtDay(now))}</h1><span class="v5-muted">${waitCnt} waiting on you, ${workCnt} running</span></div>${homeCompHtml}${approvalBannerHtml ? `<div style="margin-bottom:20px">${approvalBannerHtml}</div>` : ''}${waitSecHtml}${reviewSecHtml}</div>`;
  } else if (ui.route === 'project') {
    const p = projects.find(x => x.slug === activeProjSlug) || (!activeProjSlug ? { slug: '', label: 'General', tasks: [], rep: null } : (projects[0] || { slug: activeProjSlug, label: prettySlug(activeProjSlug), tasks: [], rep: null }));
    const { agents, ownerTasks } = groupProjectAgents(p.tasks, regProjs), pCtx = taskCtxFor([]), pBuckets = countAgentFilterBuckets(agents, pCtx), pTabs = buildTaskFilterTabs({ ...pBuckets, notStarted: pBuckets.notStarted + ownerTasks.filter(t => isTaskNotStarted(t, pCtx)).length, done: pBuckets.done + ownerTasks.filter(isTaskDone).length });
    const q = (ui.projQuery || '').trim().toLowerCase(), flt = effectiveTaskFilter(ui.projFilter, pTabs), shownAgents = agents.filter(a => matchesAgentFilter(a, flt, pCtx) && (!q || `${a.title} ${a.harness} ${a.tasks.map(t => `${t.title || ''} ${t.session_title || ''} ${t.outcome || ''} ${t.id}`).join(' ')}`.toLowerCase().includes(q))).slice(0, 80);
    const shownOwnerTasks = (flt === 'not_started' || flt === 'done') ? ownerTasks.filter(t => matchesTaskFilter(t, flt, pCtx) && (!q || `${t.title || ''} ${t.outcome || ''} ${t.id}`.toLowerCase().includes(q))) : [], shownTaskCount = shownAgents.reduce((n, a) => n + filterVisibleSessionTasks(a.tasks).length, 0);
    const summary = shownAgents.length ? `${shownAgents.length} ${shownAgents.length === 1 ? 'agent' : 'agents'}, ${shownTaskCount} ${shownTaskCount === 1 ? 'task' : 'tasks'}` : 'No agents';
    const agentMeta = a => a.waiting > 0 ? `<span class="v5-exc${a.hasError ? ' alert' : ''}">${esc(a.hasError ? 'Attention' : (a.waiting > 1 ? `${a.waiting} waiting` : 'Waiting'))}</span>` : (a.working > 0 ? `<span class="v5-meta">Running, ${a.total} ${a.total === 1 ? 'task' : 'tasks'}</span>` : `<span class="v5-meta">${a.total} ${a.total === 1 ? 'task' : 'tasks'}${agoShort(now, a.latest) ? `, ${esc(agoShort(now, a.latest))}` : ''}</span>`);
    const agentsSec = (shownAgents.length || shownOwnerTasks.length) ? `<section class="v5-grp"><div class="v5-flat-list">${shownOwnerTasks.map(t => taskRowHtml(t, { ctx: pCtx })).join('')}${shownAgents.map(a => v5Row(a.title, agentMeta(a), `data-v5-agent="${esc(a.key)}" data-v5-agent-task="${a.rep.id}"`, esc, 'v5-srow')).join('')}</div></section>` : `<div class="v5-flat-empty"><span class="v5-muted">${esc(taskFilterEmptyText(flt))}</span></div>`;
    main = `<div class="v5-sub-bar"><div class="v5-hdr-left"><span class="v5-hdr-title" title="${esc(p.label)}">${esc(p.label)}</span></div><div class="v5-acts">${pTabs.length ? v5FilterTabs(pTabs, flt, 'data-v5-pfilt', esc, pBuckets.unread) : ''}${rpToggleBtn(0)}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:20px"><div><h1 class="v5-h1">${esc(p.label)}</h1><div class="v5-meta" style="margin-top:4px">${esc(summary)}</div></div><input id="v5-proj-q" class="v5-in" type="search" value="${esc(ui.projQuery || '')}" placeholder="Filter ${esc(p.label)}…" aria-label="Filter project agents"></div>${agentsSec}</div></div>${renderStartComposer({ slug: p.slug || '', label: p.label || 'General' })}</div>`;
  } else if (ui.route === 'agent') {
    const namedSlug = isNamedProject(resolvedAgent?.projectSlug || reqProjSlug) ? (resolvedAgent?.projectSlug || reqProjSlug) : '';
    if (namedSlug && !leadInfo) leadInfo = deriveProjectLead(namedSlug, state, agentSubagents, { preferredAgentKey: ui.agentKey });
    const agent = (namedSlug && leadInfo?.leadAgent) ? leadInfo.leadAgent : resolvedAgent;
    const projSlug = agent?.projectSlug || namedSlug || '', projMeta = regProjs.find(p => String(p?.slug || '').toLowerCase() === projSlug.toLowerCase()) || projects.find(p => p.slug === projSlug);
    const projLabel = projectDisplayLabel(projSlug, projMeta) || leadInfo?.label || prettySlug(projSlug);
    const projDefaultNodes = projMeta?.default_nodes ?? projMeta?.defaultNodes ?? [], gitBranch = String(rightPanel?.changesState?.branch || projMeta?.branch || '').trim();
    if (!agent && namedSlug) {
      const rt = sessionRuntimeStatus(null, [], { vmConnected, defaultNodes: projDefaultNodes });
      const subLbl = rt.location || gitBranch || rt.label, rtIco = rt.isCloud ? IC.cloud : IC.laptop;
      const hasTimeline = Boolean((promptTimeline?.prompts?.length || 0) > 0 || optimisticPrompts.length > 0);
      const emptyOrTl = hasTimeline
        ? `<section class="v5-grp">${renderPromptTimelineHtml({ timeline: promptTimeline, tasks: [], allTasks: tasks, subagents: [], projects: regProjs, fallbackLogs: [], optimisticPrompts, projectSlug: namedSlug, expandedTraces, expandedSteps, expandedReplies, traceCache, loading: promptTimelineLoading, loadingOlder: promptTimelineLoadingOlder, now, renderMd, esc })}</section>`
        : `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Agent tasks</h2></div><div class="v5-flat-empty"><span class="v5-muted">No agent tasks in ${esc(projLabel)} yet.</span></div></section>`;
      main = `<div class="v5-sub-bar"><div class="v5-hdr-left"><span class="v5-hdr-title" title="${esc(projLabel)}">${esc(projLabel)}</span>${subLbl ? `<button type="button" class="v5-hdr-sub" data-v5-runtime-menu="1" data-v5-runtime="${esc(rt.location || 'unknown')}" title="${esc(rt.label)}">${rtIco}<span>${esc(subLbl)}</span></button>` : ''}</div><div class="v5-acts">${rpToggleBtn(0)}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${emptyOrTl}</div></div>${renderStartComposer({ slug: namedSlug, label: projLabel })}</div>`;
    } else if (!agent) {
      main = `<div class="v5-sub-bar"><div class="v5-hdr-left"><span class="v5-hdr-title">Agent session</span></div></div><div class="v5-canvas"><div class="v5-flat-empty"><span class="v5-muted">Agent session not found.</span></div></div>`;
    } else {
      const agentTasks = agent.tasks.filter(t => t.assignee !== 'owner'), tx = sessionTransferMeta(agent.rep);
      const ownerTasks = namedSlug && leadInfo ? (leadInfo.ownerTasks || []) : tasks.filter(t => t && t.assignee === 'owner' && t.status !== 'dropped' && !isBg(t) && sessionGroupKey(t) === agent.key);
      const sortedSubs = namedSlug && leadInfo ? leadInfo.secondarySubagents : sortSessionSubagents(agentSubagents), runningSubs = sortedSubs.filter(isSubWorking), ownerWaitingSubs = sortedSubs.filter(isSubOwnerWaiting);
      const waitSubBadgeCnt = Math.max(ownerWaitingSubs.length, Number(agent.subOwnerWaiting || 0));
      panelSubagents = sortedSubs;
      const rt = sessionRuntimeStatus(agent.rep, agentTasks, { activeSubsCount: runningSubs.length, vmConnected, defaultNodes: projDefaultNodes });
      const isTransferring = Boolean(Number(ui.transferringTaskId || 0) > 0 && agentTasks.some(x => +x.id === +ui.transferringTaskId)), txStatus = String(ui.transferStatusText || 'Transferring to Cloud…');
      const txBanner = isTransferring ? `<div class="v5-tx-banner" role="status" aria-live="polite"><i class="spin" aria-hidden="true"></i><span>${esc(txStatus)}</span></div>` : '';
      const taskCtx = taskCtxFor(sortedSubs), visibleAgentTasks = filterVisibleSessionTasks(agentTasks, taskCtx), buckets = countTaskFilterBuckets(visibleAgentTasks, taskCtx);
      const unreadDoneTasks = visibleAgentTasks.filter(isTaskUnreadDone), unreadDoneCount = buckets.unread;
      const filterTabs = buildTaskFilterTabs({ ...buckets, notStarted: buckets.notStarted + ownerTasks.filter(t => isTaskNotStarted(t, taskCtx)).length, done: buckets.done + ownerTasks.filter(isTaskDone).length, prompts: optimisticPrompts.length + (promptTimeline?.prompts?.length || (visibleAgentTasks.length > 0 ? 1 : 0)) }), atf = effectiveTaskFilter(ui.agentTaskFilter, filterTabs);
      const filteredTasks = ((atf === 'not_started' || atf === 'done') ? [...ownerTasks, ...visibleAgentTasks] : visibleAgentTasks).filter(t => matchesTaskFilter(t, atf, taskCtx)), orderedTasks = atf === 'done' ? sortDoneTasks(filteredTasks) : filteredTasks;
      const threadGroups = groupFollowUpThreads(orderedTasks, { allTasks: tasks, subagents: sortedSubs, projects: regProjs, expandedSet: expandedThreads, collapsedSet: collapsedThreads, defaultExpandAll: atf === 'not_started' || atf === 'in_progress' }), visGroups = threadGroups.slice(0, taskLimit);
      const filterCtrl = filterTabs.length ? v5FilterTabs(filterTabs, atf, 'data-v5-atfilt', esc, unreadDoneCount) : `<span class="v5-meta">${visibleAgentTasks.length}</span>`;
      const unreadAids = [...new Set(unreadDoneTasks.map(t => Number(t.agent_id || 0)).filter(n => n > 0))], marAid = unreadAids.length === 1 ? unreadAids[0] : (unreadAids.length === 0 ? Number(agent.rep?.agent_id || 0) : 0);
      const markAllBtn = unreadDoneCount >= 2 ? `<button type="button" class="v5-ghost-link" data-v5-mark-all-read="1" data-v5-mar-proj="${esc(projSlug)}" data-v5-mar-agent="${marAid}">Mark all read</button>` : '';
      const subWaitRowHtml = ownerWaitingSubs.length > 0 ? `<div class="v5-srow v5-sub-wait-row"><span class="v5-dot cobalt"></span><span class="v5-trunc">${ownerWaitingSubs.length === 1 ? '1 subagent waiting for your reply' : `${ownerWaitingSubs.length} subagents waiting for your reply`}</span><button type="button" class="v5-qbtn" data-v5-open-sub="${esc(ownerWaitingSubs[0].id)}">Open subagent</button></div>` : '';
      const renderGroupHtml = g => {
        if (!g.children.length) return taskRowHtml(g.parent, { ctx: taskCtx });
        const n = g.children.length, tBtn = `<button type="button" class="v5-thread-btn" data-v5-thread-toggle="${g.rootKey}" aria-expanded="${g.expanded}" title="${g.expanded ? 'Collapse follow-ups' : 'Expand follow-ups'}"><span>${n} ${n === 1 ? 'follow-up' : 'follow-ups'}</span>${g.expanded ? CHEV_DOWN : CHEV}</button>`;
        return `<div class="v5-thread-grp" data-v5-thread="${g.rootKey}">${taskRowHtml(g.parent, { ctx: taskCtx, threadBtnHtml: tBtn })}${g.expanded ? `<div class="v5-thread-kids">${g.children.map(c => taskRowHtml(c, { ctx: taskCtx, isChild: true })).join('')}</div>` : ''}</div>`;
      };
      const mainListHtml = atf === 'prompts'
        ? `${subWaitRowHtml ? `<div class="v5-flat-list" style="margin-bottom:14px">${subWaitRowHtml}</div>` : ''}${renderPromptTimelineHtml({ timeline: promptTimeline, tasks: visibleAgentTasks, allTasks: tasks, subagents: sortedSubs, projects: regProjs, fallbackLogs: sessionLogsRows, optimisticPrompts, projectSlug: projSlug, expandedTraces, expandedSteps, expandedReplies, traceCache, loading: promptTimelineLoading, loadingOlder: promptTimelineLoadingOlder, now, renderMd, esc })}`
        : `<div class="v5-flat-list">${subWaitRowHtml}${visGroups.length ? `${visGroups.map(renderGroupHtml).join('')}${moreTasksBtn(threadGroups.length - visGroups.length)}` : (!subWaitRowHtml ? `<div class="v5-flat-empty"><span class="v5-muted">${esc(taskFilterEmptyText(atf))}</span></div>` : '')}</div>`;
      const body = `${txBanner}${approvalBannerHtml ? `<div style="margin-bottom:16px">${approvalBannerHtml}</div>` : ''}<section class="v5-grp">${mainListHtml}</section>`;
      const rtIco = rt.isCloud ? IC.cloud : IC.laptop, subLbl = rt.location || gitBranch || rt.label;
      const subTitle = gitBranch && subLbl !== gitBranch ? `${rt.label} (${gitBranch})` : rt.label;
      const subBtn = subLbl ? `<button type="button" class="v5-hdr-sub" data-v5-runtime-menu="1" data-v5-runtime="${esc(rt.location || 'unknown')}" data-v5-runtime-task="${agent.rep?.id || 0}" title="${esc(subTitle)}">${rtIco}<span>${esc(subLbl)}</span></button>` : '';
      const txBusyBtn = isTransferring ? `<button type="button" class="v5-qbtn on v5-tx-busy" data-v5-transfer="${+ui.transferringTaskId}" data-v5-target="hive" disabled aria-busy="true"><i class="spin" aria-hidden="true"></i><span>${esc(txStatus)}</span></button>` : '';
      const hdrLeft = namedSlug ? filterCtrl : `<span class="v5-hdr-title" title="${esc(agent.title)}">${esc(agent.title)}</span>${filterCtrl}`;
      const composer = renderSessComposer({ active: !hasOverlay, scopeKey: `sess:${agent.key}`, dockClean: true });
      main = `<div class="v5-sub-bar"><div class="v5-hdr-left">${hdrLeft}</div><div class="v5-acts">${markAllBtn}${txBusyBtn}${subBtn}${rpToggleBtn(waitSubBadgeCnt)}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>`;
    }
  } else if (ui.route === 'task') {
    const t = tasks.find(x => +x.id === +ui.taskId), agent = resolvedAgent;
    const projSlug = agent?.projectSlug || canonicalProjectSlug(t?.project, regProjs), projMeta = regProjs.find(p => String(p?.slug || '').toLowerCase() === projSlug.toLowerCase()) || projects.find(p => p.slug === projSlug), projLabel = projectDisplayLabel(projSlug, projMeta);
    const body = renderTaskDetailBody(t, { aprHtml: approvalBannerHtml, outHtml: taskOutcomeHtml, errRecHtml: taskErrorRecoveryHtml });
    const composer = agent ? renderSessComposer({ active: !hasOverlay, associatedTask: t && t.assignee !== 'owner' ? t : null, scopeKey: `sess:${agent.key}`, choicesChip: taskChoicesChip, dockClean: false }) : '';
    const backBtn = `<button type="button" class="v5-back-btn" data-v5-proj="${esc(projSlug)}" title="${esc(`Back to ${projLabel}`)}">${BACK_ARROW}<span>${esc(projLabel)}</span></button>`;
    const content = composer ? `<div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>` : `<div class="v5-canvas">${body}</div>`;
    main = `<div id="v5-task-canvas" class="v5-task-canvas"><div class="v5-sub-bar"><div class="v5-crumb">${backBtn}</div><div class="v5-acts">${unreadNav ? renderUnreadStepperHtml(unreadNav, esc) : ''}${rpToggleBtn(0)}</div></div>${content}</div>`;
  } else if (ui.route === 'addons') {
    const tab = ui.addonsTab === 'marketplace' ? 'marketplace' : 'installed', list = tab === 'installed' ? apps : (market || []), have = new Set(apps.map(a => a.slug));
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Add-ons</h1>${v5Tabs([['installed', `Installed (${apps.length})`], ['marketplace', `Marketplace (${(market || []).length})`]], tab, 'data-v5-atab', esc)}</div><div class="v5-flat-list">${list.length ? list.map(a => { const exp = ui.expKey === `a:${a.slug}`, inst = have.has(a.slug); return `<div class="v5-srow" data-v5-exp="a:${esc(a.slug)}" role="button" tabindex="0" title="${esc(a.title || a.slug)}"><span class="v5-trunc">${esc(cleanLabel(a.title || a.slug))}</span><span class="v5-acts" style="flex:none">${tab === 'marketplace' && !inst ? `<button type="button" class="v5-qbtn" data-v5-install="${esc(a.slug)}">Install</button>` : `<span class="v5-meta">${inst && tab === 'marketplace' ? 'Installed' : (a.kind === 'addon' ? 'Add-on' : 'Interface')}</span>`}<span class="v5-chev">${CHEV}</span></span></div>${exp ? `<div class="v5-exp"><div>${esc(a.description || 'Hive workspace interface.')}</div><div class="v5-acts" style="margin-top:10px">${inst ? `<a class="v5-qbtn" href="/app/${esc(a.slug)}" target="_blank" rel="noopener">Open add-on ↗</a>` : ''}<span class="v5-meta">${esc(a.slug)}</span></div></div>` : ''}`; }).join('') : `<div class="v5-flat-empty"><span class="v5-muted">${tab === 'marketplace' && !market ? 'Loading marketplace…' : 'No add-ons yet.'}</span></div>`}</div></div>`;
  } else if (ui.route === 'view') {
    main = `<div class="v5-canvas">${renderKnowledgeViewHtml({ views, ui, now, esc })}</div>`;
  } else if (ui.route === 'alwayson') {
    main = renderAlwaysOnOverviewHtml({ alwaysOn, tasks, now, esc });
  } else if (ui.route === 'alwayson_agent') {
    main = renderAlwaysOnDetailHtml({ alwaysOn, alwaysOnId: ui.alwaysOnId, orchestratorLogsHtml, now, esc });
  }
  let taskOverlayHtml = '';
  if (hasOverlay) {
    const ovT = tasks.find(x => +x.id === +ui.overlayTaskId), ovTitle = cleanLabel(ovT?.title || ovT?.session_title || 'Task'), ovSlug = canonicalProjectSlug(ovT?.project, regProjs);
    const ovProjMeta = regProjs.find(p => String(p?.slug || '').toLowerCase() === ovSlug.toLowerCase()) || projects.find(p => p.slug === ovSlug), ovProjLabel = projectDisplayLabel(ovSlug, ovProjMeta);
    const ovAgent = ovT && ovT.assignee !== 'owner' ? (allAgents.find(a => a.key === sessionGroupKey(ovT)) || (isNamedProject(ovSlug) ? deriveProjectLead(ovSlug, state).leadAgent : null)) : null;
    const backLabel = ui.route === 'home' ? 'Home' : (isNamedProject(ovSlug) ? ovProjLabel : (ovAgent?.title || ovProjLabel || 'Back'));
    const ovBody = `<div class="v5-task-ov-inner">${renderTaskDetailBody(ovT, { aprHtml: overlayApprovalHtml || '', outHtml: overlayOutcomeHtml ?? taskOutcomeHtml, errRecHtml: overlayErrorRecoveryHtml || taskErrorRecoveryHtml })}</div>`;
    const ovComp = ovT && ovT.assignee !== 'owner' && ovAgent ? renderSessComposer({ active: true, fus: overlayFollowUps ?? [], qs: overlayQuotes ?? [], els: overlayElements ?? [], atts: overlayAttachments ?? [], mentions: overlayMentions ?? [], draft: overlayDraft ?? '', associatedTask: ovT, choicesChip: taskChoicesChip, dockClean: false }) : '';
    const ovOwnerAct = ovT && ovT.assignee === 'owner' && ovT.status !== 'done' ? `<button type="button" class="v5-qbtn" data-v5-owner-done="${ovT.id}">Mark complete</button>` : '';
    const waitSubsCnt = panelSubagents.filter(isSubOwnerWaiting).length;
    main = `<div id="v5-task-canvas" class="v5-task-canvas" data-v5-task-canvas="${ui.overlayTaskId}"><header class="v5-sub-bar v5-task-ov-head"><div class="v5-crumb"><button type="button" class="v5-back-btn" data-v5-close-task-overlay="btn" title="${esc(`Back to ${backLabel} (Esc)`)}">${BACK_ARROW}<span>${esc(backLabel)}</span></button></div><div class="v5-acts" style="flex:none">${ovOwnerAct}${renderUnreadStepperHtml(unreadNav, esc)}${rpToggleBtn(waitSubsCnt)}</div></header><div class="v5-agent-wrap"><div class="v5-agent-scroll v5-task-ov-body">${ovBody}</div>${ovComp}</div></div>`;
  }
  const rightPanelHtml = renderRightPanelHtml({ ...(rightPanel || {}), subagents: panelSubagents, openSubId: ui.openSubId || '', openSubTranscript, subTranscriptsById, projectSlug: rightPanel?.projectSlug || activeProjSlug, now, renderMd, esc });
  const ctxMenuHtml = renderContextMenuHtml(ui.ctxMenu);
  const isKnowledgeSettings = ui.settingsTab ? ui.settingsTab === 'knowledge' : v5KnowledgeSettingsActive;
  const resolvedSettingsBody = ui.settingsOpen ? decorateSettingsBodyWithKnowledge(settingsBodyHtml, { isKnowledge: isKnowledgeSettings, knowledgeHtml: isKnowledgeSettings ? renderKnowledgeViewHtml({ views, ui, now, esc }) : '' }) : '';
  const modal = ui.settingsOpen ? `<div class="v5-backdrop" data-v5-close-modal="backdrop" role="dialog" aria-modal="true" aria-label="Settings"><div class="v5-modal"><div class="v5-modal-head v5-flex-sb"><span class="v5-h2">Settings</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-close-modal="btn" aria-label="Close settings"><span class="v5-kbd-hint">Esc</span><span class="v5-mob-only" aria-hidden="true">Close</span></button></div></div><div class="v5-modal-body">${resolvedSettingsBody}</div></div></div>` : '';
  const toast = ui.toast ? `<div class="v5-toast" role="status"><div class="v5-flex-sb"><span class="v5-h2">${esc(ui.toast.title)}</span><button type="button" class="v5-qbtn" data-v5-toast-close="1">Dismiss</button></div>${ui.toast.detail ? `<div class="v5-muted">${esc(ui.toast.detail)}</div>` : ''}${ui.toast.cmd ? `<div class="v5-cmd">${esc(ui.toast.cmd)}</div>` : ''}<div class="v5-acts">${ui.toast.cmd ? '<button type="button" class="v5-pbtn" data-v5-copy-toast="1">Copy command</button>' : ''}${ui.toast.taskId ? `<button type="button" class="v5-qbtn" data-v5-agent-task="${ui.toast.taskId}">Open session</button>` : ''}</div></div>` : '';
  const rpFull = Boolean(rightPanel?.open && rightPanel?.fullscreen), rpStyle = rightPanel?.width ? ` style="--v5-rp-w:${Math.round(Number(rightPanel.width))}px"` : '';
  const mobProjMeta = activeProjSlug ? (regProjs.find(p => String(p?.slug || '').toLowerCase() === activeProjSlug.toLowerCase()) || projects.find(p => p.slug === activeProjSlug)) : null;
  const mobHasCtx = ['project', 'agent', 'task'].includes(ui.route) || hasOverlay;
  const mobTitle = mobHasCtx ? (activeProjSlug ? (projectDisplayLabel(activeProjSlug, mobProjMeta) || prettySlug(activeProjSlug)) : (resolvedAgent?.title || 'General')) : ({ home: 'Home', addons: 'Add-ons', view: 'Knowledge', alwayson: 'Always-On', alwayson_agent: 'Always-On' }[ui.route] || 'Hive');
  const mobRt = mobHasCtx ? sessionRuntimeStatus(resolvedAgent?.rep || null, resolvedAgent?.tasks || [], { vmConnected, defaultNodes: mobProjMeta?.default_nodes ?? mobProjMeta?.defaultNodes ?? [] }) : null;
  const mobCenter = mobRt ? `<button type="button" class="v5-mob-ctx" data-v5-runtime-menu="1" data-v5-runtime="${esc(mobRt.location || 'unknown')}" data-v5-runtime-task="${resolvedAgent?.rep?.id || 0}" title="${esc(mobRt.label)}"><span class="v5-trunc">${esc(mobTitle)}</span><span class="v5-mob-rt" aria-hidden="true">${mobRt.isCloud ? IC.cloud : IC.laptop}</span></button>` : `<span class="v5-mob-ctx"><span class="v5-trunc">${esc(mobTitle)}</span></span>`;
  const mobRight = mobHasCtx ? rpToggleBtn(panelSubagents.filter(isSubOwnerWaiting).length) : '';
  return `<div class="v5-shell${ui.drawerOpen ? ' drawer-open' : ''}${rpOpen ? ' rpanel-open' : ''}${rpFull ? ' rpanel-full' : ''}"${rpStyle}><div class="v5-mob-bar"><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-drawer="1" aria-label="Open navigation">Menu</button>${mobCenter}${mobRight}</div><div class="v5-scrim" data-v5-drawer="0"></div>${rail}<div id="v5-main" class="v5-main" role="main">${main}</div>${rightPanelHtml}</div><div id="v5-overlay-slot">${taskOverlayHtml}</div><div id="v5-ctx-slot">${ctxMenuHtml}</div><div id="v5-qopen-slot">${quickOpenHtml}</div>${modal}${toast}`;
}
