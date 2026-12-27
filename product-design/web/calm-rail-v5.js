// Hive unified shell (Project -> Agent Session -> Task) + Structured Multi-Field Review.
import { isNeedsError, isPanelTaskUnread, reconcileLogDelivery, MAX_ATTACHMENT } from './chat.js';
import { cleanLabel, prettySlug, isNamedProject, isSecondaryProjectSubagent, sessionGroupKey, sortSessionSubagents, stableSessionTitle, canonicalProjectSlug, ACTIVE_AGENT_STATUSES, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents, groupProjectAgents, mergeProjectSubagents, deriveProjectLead, groupProjectTasks, deriveViews, isBg, isSub, isSubError, isSubWorking, sessionTransferMeta, sessionRuntimeStatus, hasStructuredReviewFields, normalizeReviewField, resolveReviewFields, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, formatStructuredReviewSummary, buildStructuredReviewPayload } from './calm-rail-v5-model.js';
import { renderRightPanelHtml, createRightPanelController, formatPickedElementPrompt, extractInteractiveDeliverables, renderInteractiveDeliverablesHtml, buildProjectFileTree } from './calm-rail-v5-right-panel.js';
export { cleanLabel, prettySlug, isNamedProject, isSecondaryProjectSubagent, sessionGroupKey, sortSessionSubagents, stableSessionTitle, canonicalProjectSlug, ACTIVE_AGENT_STATUSES, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents, groupProjectAgents, mergeProjectSubagents, deriveProjectLead, groupProjectTasks, deriveViews, sessionTransferMeta, sessionRuntimeStatus, hasStructuredReviewFields, normalizeReviewField, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, formatStructuredReviewSummary, buildStructuredReviewPayload } from './calm-rail-v5-model.js';
export { renderRightPanelHtml, extractInteractiveDeliverables, renderInteractiveDeliverablesHtml, buildProjectFileTree } from './calm-rail-v5-right-panel.js';

const ico = (b, sz = 0, sw = 1.6) => `<svg${sz ? ` width="${sz}" height="${sz}"` : ''} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const CHEV = ico('<polyline points="9 18 15 12 9 6"/>', 14, 1.8), CHECK = ico('<polyline points="20 6 9 17 4 12"/>', 11, 2.5);
const IC = {
  home: ico('<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5.5v-6.5h-5V21H4a1 1 0 0 1-1-1z"/>'),
  addons: ico('<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>'),
  plus: ico('<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>'),
  knowledge: ico('<path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"/><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"/>'),
  panel: ico('<rect x="3" y="3" width="18" height="18" rx="2"/><line x1="15" y1="3" x2="15" y2="21"/>', 14, 1.7),
  gear: ico('<circle cx="12" cy="12" r="3"/><path d="M12 2v3m0 14v3M4.9 4.9l2.1 2.1m10 10 2.1 2.1M2 12h3m14 0h3M4.9 19.1 7 17m10-10 2.1-2.1"/>'),
  send: ico('<line x1="12" y1="19" x2="12" y2="5"/><polyline points="5 12 12 5 19 12"/>', 14, 1.9),
  cloud: ico('<path d="M17.5 19H7a4.5 4.5 0 0 1-.4-8.98A5.5 5.5 0 0 1 17.2 8.2 3.8 3.8 0 0 1 17.5 19z"/>', 13, 1.7),
  device: ico('<rect x="3" y="4" width="18" height="12" rx="2"/><line x1="2" y1="20" x2="22" y2="20"/>', 13, 1.7),
};

const runtimeBadgeHtml = (rt, esc) => !rt?.label ? '' : `<span class="v5-rt-badge ${rt.tone}" data-v5-runtime="${esc(rt.location || 'unknown')}">${rt.tone !== 'neutral' ? '<span class="v5-rt-dot" aria-hidden="true"></span>' : ''}${rt.icon === 'cloud' ? IC.cloud : IC.device}<span>${esc(rt.label)}</span></span>`;
const srDrafts = new Map(), srSubmitted = new Map(), srErrShown = new Set(), srBusy = new Set(), srKey = (tid, cid) => `${+tid || 0}:${cid || ''}`;
export const getStructuredDraft = (tid, clarify) => ({ ...defaultStructuredAnswers(clarify?.fields || []), ...(srDrafts.get(srKey(tid, clarify?.id)) || {}) });
export function structuredReviewHtml({ task, clarify, values = null, submitted = null, submitting = false, showValidation = false, esc }) {
  if (!hasStructuredReviewFields(clarify)) return '';
  const tid = +(task?.id || clarify?.task_id || 0), cid = String(clarify?.id || ''), key = srKey(tid, cid), cur = values || getStructuredDraft(tid, clarify), subTxt = submitted ?? srSubmitted.get(key) ?? null, busy = submitting || srBusy.has(key), showErr = showValidation || srErrShown.has(key);
  if (subTxt) return `<section id="structured-review" class="sr-card" data-task-id="${tid}" data-clarify-id="${esc(cid)}" aria-label="Submitted review"><div class="v5-pad v5-col" style="gap:8px"><div style="display:flex;align-items:center;gap:8px;font-weight:500;color:var(--good)">${CHECK}<span>Response sent</span></div><div class="v5-muted" style="white-space:pre-wrap">${esc(subTxt)}</div></div></section>`;
  const entries = resolveReviewFields(clarify.fields, cur), { valid, missing } = validateStructuredReview(clarify.fields, cur), missIds = new Set(missing.map(m => m.id)), mod = isStructuredReviewModified(clarify.fields, cur), q = String(clarify.question || task?.need || 'Review details before proceeding').trim(), why = String(clarify.why || '').trim(), safe = v => JSON.stringify(v).replace(/"/g, '&quot;'), tip = h => h ? ` title="${esc(h)}"` : '';
  const rows = entries.map(({ f, val }) => {
    const err = showErr && missIds.has(f.id) ? '<div class="sr-error">Required before sending.</div>' : '';
    if (f.kind === 'choice' || f.kind === 'multi') { const sel = f.kind === 'multi' ? new Set(val) : null; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><span class="v5-meta"${tip(f.hint)}>${esc(f.label)}</span><div class="sr-choices" role="${f.kind === 'multi' ? 'group' : 'radiogroup'}" aria-label="${esc(f.label)}">${f.options.map(o => `<button type="button" class="sr-opt" data-sr-choice="${esc(f.id)}" aria-pressed="${f.kind === 'multi' ? (sel.has(o.value) || sel.has(o.label)) : (val === o.value || val === o.label)}"${tip(o.detail || f.hint)} onclick="window.${f.kind === 'multi' ? '__hiveSrMulti' : '__hiveSrSet'}?.(${tid},${safe(cid)},${safe(f.id)},${safe(o.value)})">${esc(o.label)}</button>`).join('')}</div>${err}</div>`; }
    if (f.kind === 'toggle' || f.kind === 'confirm') { const tg = f.kind === 'toggle'; return `<div class="sr-field" data-sr-field="${esc(f.id)}"><button type="button" class="${tg ? 'sr-trow' : 'sr-crow'}" role="${tg ? 'switch' : 'checkbox'}" aria-checked="${val}"${tip(f.hint)} onclick="window.__hiveSrSet?.(${tid},${safe(cid)},${safe(f.id)},${!val})">${tg ? `<span>${esc(f.label)}</span><span class="sr-sw" aria-hidden="true"></span>` : `<span class="sr-cbox" aria-hidden="true">${CHECK}</span><span>${esc(f.label)}</span>`}</button>${err}</div>`; }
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


const fmtDay = now => { try { return new Date(now || Date.now()).toLocaleDateString(undefined, { weekday: 'long', month: 'short', day: 'numeric' }); } catch { return 'Today'; } };
const agoS = (now, at) => !at ? '' : (() => { const m = Math.max(0, (now - at) / 60000); return m < 1 ? 'now' : m < 60 ? `${m | 0}m` : m < 1440 ? `${m / 60 | 0}h` : `${m / 1440 | 0}d`; })();
const v5Tabs = (items, cur, attr, esc) => `<div class="v5-tabs" role="tablist">${items.map(([id, lbl]) => `<button type="button" class="v5-tbtn${cur === id ? ' on' : ''}" ${attr}="${esc(id)}">${esc(lbl)}</button>`).join('')}</div>`;
const v5Row = (title, right, attrs, esc, cls = 'v5-srow', lead = '', tip = '') => `<button type="button" class="${cls}" ${attrs} title="${esc(tip || title)}">${lead}<span class="v5-trunc">${esc(cleanLabel(title))}</span><span class="v5-acts" style="flex:none;flex-wrap:nowrap">${right}<span class="v5-chev">${CHEV}</span></span></button>`;

export function taskRowDotClass(t) {
  if (t?.status === 'needs') return isNeedsError(t) ? 'v5-dot alert' : 'v5-dot cobalt';
  if (t?.status === 'done' && isPanelTaskUnread(t)) return 'v5-dot good';
  return 'v5-dot';
}

export function renderCalmRailShellHtml({
  state, ui, projects, views, market,
  folderProjects = null, standaloneSessions = null, rightPanel = null, renderMd = null,
  taskOutcomeHtml = '', settingsBodyHtml = '', approvalBannerHtml = '',
  agentLogsHtml = '', agentSubagents = [], openSubTranscript = null,
  sessFollowUps = [], sessQuotes = [], sessElements = [], sessAttachments = [], sessDraft = '',
  taskErrorRecoveryHtml = '', orchestratorLogsHtml = '',
  overlayOutcomeHtml = null, overlayApprovalHtml = '', overlayErrorRecoveryHtml = '', taskOutcomeText = '', overlayOutcomeText = '',
  overlayFollowUps = null, overlayQuotes = null, overlayElements = null, overlayAttachments = null, overlayDraft = null,
  homeAttachments = [], homeDraft = '', leadAttachments = [], leadDraft = '',
  newSessionDraft = '', newSessionFolder = '', esc,
}) {
  const now = state?.now || Date.now(), tasks = state?.tasks || [], aps = state?.approvals || [], apps = state?.apps || [], alwaysOn = state?.always_on_agents || [], regProjs = state?.projects || [];
  const waitT = tasks.filter(t => t && t.status === 'needs' && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner');
  const workT = tasks.filter(t => t && ACTIVE_AGENT_STATUSES.has(t.status) && !isBg(t) && !isSub(t, regProjs) && t.assignee !== 'owner');
  const waitCnt = waitT.length + aps.length;
  const fProjects = folderProjects ?? deriveFolderProjects(state), sSessions = standaloneSessions ?? deriveStandaloneSessions(state);
  const railTab = ui.railTab === 'sessions' ? 'sessions' : 'projects';
  const vmConnected = Boolean((state?.nodes || []).some(n => String(n?.kind || '').toLowerCase() === 'vm' && (now - Number(n?.seen || 0)) < 90000));
  const allAgents = deriveProjectAgents(tasks, regProjs);
  const reqProjSlug = canonicalProjectSlug(ui.projectSlug, regProjs);
  const hasOverlay = Number(ui.overlayTaskId || 0) > 0;
  let leadInfo = null;
  const resolvedAgent = ui.route === 'agent'
    ? (allAgents.find(a => a.key === ui.agentKey)
      || (ui.agentRepId ? allAgents.find(a => a.tasks.some(x => +x.id === +ui.agentRepId)) : null)
      || (isNamedProject(reqProjSlug) ? (leadInfo = deriveProjectLead(reqProjSlug, state, agentSubagents), leadInfo.leadAgent) : null))
    : (ui.route === 'task' && ui.taskId ? (() => { const curT = tasks.find(x => +x.id === +ui.taskId); return curT ? allAgents.find(a => a.key === sessionGroupKey(curT)) || null : null; })() : null);
  const activeProjSlug = resolvedAgent ? resolvedAgent.projectSlug : reqProjSlug;
  const activeAgentKey = resolvedAgent?.key || ui.agentKey || '';
  const locIconHtml = rt => `<span class="v5-rail-loc" data-v5-loc="${rt.isCloud ? 'cloud' : 'local'}" title="${esc(rt.location || (rt.isCloud ? 'Cloud' : 'Local'))}">${rt.icon === 'cloud' ? IC.cloud : IC.device}</span>`;
  const pBtn = p => {
    const actCnt = Number(p.active ?? p.working ?? 0), waitCntP = Number(p.waiting || 0), doneCnt = Number(p.done || 0), unreadDone = Number(p.unreadDone || 0);
    const sm = sidebarRowMeta({ waiting: waitCntP, unreadDone, done: doneCnt, active: actCnt });
    const pLead = isNamedProject(p.slug) ? deriveProjectLead(p.slug, state).leadAgent : null;
    const pRep = isNamedProject(p.slug) ? (pLead?.rep || null) : p.rep;
    const pTasks = isNamedProject(p.slug) ? (pLead ? pLead.tasks.filter(t => t.assignee !== 'owner') : []) : (p.tasks || []).filter(t => t.assignee !== 'owner');
    const pRt = sessionRuntimeStatus(pRep, pTasks, { vmConnected, defaultNodes: p.defaultNodes });
    const tipParts = [unreadDone > 0 ? `${unreadDone} unread completed` : '', doneCnt > 0 ? `${doneCnt} done` : '', actCnt > 0 ? `${actCnt} running` : ''].filter(Boolean);
    const tip = tipParts.length ? `${p.label} (${tipParts.join(', ')})` : p.label;
    return `<button type="button" class="v5-rbtn${(ui.route === 'project' || ui.route === 'agent' || ui.route === 'task') && activeProjSlug === p.slug ? ' on' : ''}" data-v5-proj="${esc(p.slug)}" title="${esc(tip)}"><span class="v5-dot${sm.dotCls}"></span>${locIconHtml(pRt)}<span class="v5-trunc">${esc(p.label)}</span>${sm.text !== '' ? `<span class="v5-meta${sm.metaCls}">${esc(sm.text)}</span>` : ''}</button>`;
  };
  const sBtn = s => {
    const sm = sidebarRowMeta({ waiting: s.waiting, unreadDone: s.unreadDone, done: s.done, active: s.active, hasError: s.hasError, fallback: agoS(now, s.latest) });
    const sRt = sessionRuntimeStatus(s.rep, s.tasks, { vmConnected });
    const tipParts = [s.unreadDone > 0 ? `${s.unreadDone} unread completed` : '', s.done > 0 ? `${s.done} done` : '', s.active > 0 ? `${s.active} running` : ''].filter(Boolean);
    const tip = tipParts.length ? `${s.title} (${tipParts.join(', ')})` : s.title;
    const isOn = (ui.route === 'agent' || ui.route === 'task') && activeAgentKey === s.key;
    return `<button type="button" class="v5-rbtn${isOn ? ' on' : ''}" data-v5-session="${esc(s.key)}" data-v5-session-task="${s.rep?.id || 0}" title="${esc(tip)}"><span class="v5-dot${sm.dotCls}"></span>${locIconHtml(sRt)}<span class="v5-trunc">${esc(s.title)}</span>${sm.text ? `<span class="v5-meta${sm.metaCls}">${esc(sm.text)}</span>` : ''}</button>`;
  };
  const primP = fProjects.slice(0, 6), quietP = fProjects.slice(6);
  const primS = sSessions.slice(0, 10), quietS = sSessions.slice(10);
  const railListHtml = railTab === 'projects'
    ? (fProjects.length
      ? `${primP.map(pBtn).join('')}${quietP.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide quieter projects' : `Show ${quietP.length} more`}</span></button>${ui.showQuiet ? quietP.map(pBtn).join('') : ''}` : ''}`
      : '<div class="v5-rgrp-hd">No folder projects yet</div>')
    : (sSessions.length
      ? `${primS.map(sBtn).join('')}${quietS.length ? `<button type="button" class="v5-rbtn" data-v5-quiet="1"><span class="v5-meta" style="margin:0">${ui.showQuiet ? 'Hide older sessions' : `Show ${quietS.length} more`}</span></button>${ui.showQuiet ? quietS.map(sBtn).join('') : ''}` : ''}`
      : '<div class="v5-rgrp-hd">No standalone sessions yet</div>');
  const railSegHtml = `<div class="v5-tabs v5-rail-seg" role="tablist" aria-label="Sidebar list"><button type="button" class="v5-tbtn${railTab === 'projects' ? ' on' : ''}" data-v5-railtab="projects">Projects (${fProjects.length})</button><button type="button" class="v5-tbtn${railTab === 'sessions' ? ' on' : ''}" data-v5-railtab="sessions">Sessions (${sSessions.length})</button></div>`;
  const rail = `<aside id="v5-rail" class="v5-rail" aria-label="Workspace navigation"><div class="v5-flex-sb" style="padding:2px 6px"><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" data-v5-cmd="1" title="Search Hive">⌘K</button></div><nav class="v5-col" aria-label="Primary views"><button type="button" class="v5-rbtn${ui.route === 'home' ? ' on' : ''}" data-v5-route="home">${IC.home}<span>Home</span>${waitCnt ? `<span class="v5-meta">${waitCnt}</span>` : ''}</button><button type="button" class="v5-rbtn${ui.route === 'addons' ? ' on' : ''}" data-v5-route="addons">${IC.addons}<span>Add-ons</span>${apps.length ? `<span class="v5-meta">${apps.length}</span>` : ''}</button><button type="button" class="v5-rbtn${ui.route === 'new_session' ? ' on' : ''}" data-v5-route="new_session">${IC.plus}<span>New Session</span></button></nav><div class="v5-rail-groups">${railSegHtml}<div class="v5-col">${railListHtml}</div></div><div class="v5-foot v5-col"><button type="button" class="v5-rbtn${ui.route === 'view' ? ' on' : ''}" data-v5-route="view">${IC.knowledge}<span>Knowledge</span></button>${alwaysOn.length ? `<button type="button" class="v5-rbtn${ui.route === 'alwayson' || ui.route === 'alwayson_agent' ? ' on' : ''}" data-v5-route="alwayson"><span class="v5-dot"></span><span>Always-On</span><span class="v5-meta">${alwaysOn.filter(a => a.status !== 'paused').length} watching</span></button>` : ''}<button type="button" class="v5-rbtn" data-v5-settings="1">${IC.gear}<span>Settings</span><span class="v5-meta">⌘,</span></button></div></aside>`;

  const taskRowHtml = t => v5Row(
    t.title || t.session_title || 'Task',
    t.status === 'needs'
      ? `<span class="v5-exc${isNeedsError(t) ? ' alert' : ''}">${isNeedsError(t) ? 'Attention' : 'Waiting'}</span>`
      : (t.status === 'working' ? '<span class="v5-meta">Running</span>' : (t.status === 'waiting_on' ? '<span class="v5-meta">Up next</span>' : `<span class="v5-meta">${esc(agoS(now, t.updated))}</span>`)),
    `data-v5-task="${t.id}"`, esc, `v5-srow${t.status === 'done' && !isPanelTaskUnread(t) ? ' is-read' : ''}`,
    `<span class="${taskRowDotClass(t)}"></span>`
  );
  const ownerRowHtml = (ot, isHome = false) => {
    const cls = `${isHome ? 'v5-row v5-owner-home' : 'v5-srow v5-owner-row'}${ot.status === 'done' ? ' done' : ''}`;
    if (Number(ui.editingOwnerId || 0) === +ot.id) {
      return `<div class="${cls}"><form id="v5-edit-owner-form" class="v5-owner-edit-form" data-v5-edit-owner-id="${ot.id}"><input id="v5-edit-owner-inp" class="v5-in" type="text" value="${esc(ot.title || '')}" aria-label="Edit task title"><button type="submit" class="v5-qbtn">Save</button><button type="button" class="v5-qbtn" data-v5-owner-edit-cancel="1">Cancel</button></form></div>`;
    }
    const meta = ot.estimated_mins ? `<span class="v5-meta">${ot.estimated_mins}m</span>` : '';
    return `<div class="${cls}"><button type="button" class="v5-chk-btn" data-v5-owner-done="${ot.id}" aria-label="Mark complete" title="Mark complete"><span class="v5-chk">${CHECK}</span></button><button type="button" class="v5-owner-main" data-v5-task="${ot.id}" title="${esc(ot.title || 'Task')}"><span class="v5-trunc">${esc(cleanLabel(ot.title || 'Task'))}</span>${meta}</button><button type="button" class="v5-owner-edit-btn" data-v5-owner-edit="${ot.id}" aria-label="Edit task" title="Edit task">Edit</button><span class="v5-chev">${CHEV}</span></div>`;
  };
  const renderAttChips = (atts, target = 'session') => {
    let imgIdx = 0;
    return (atts || []).map((item, idx) => {
      const tAttr = target !== 'session' ? ` data-v5-att-target="${esc(target)}"` : '';
      if (item.isImage || item.preview) {
        imgIdx += 1;
        return `<span class="attachment attachment-img"><button type="button" class="att-open" data-v5-att-preview="${idx}"${tAttr} title="${esc(item.name || 'Image')} (Click to view)">Image ${imgIdx}</button><button type="button" class="att-x" data-v5-att-rm="${idx}"${tAttr} aria-label="Remove image">×</button></span>`;
      }
      return `<span class="attachment"><span>${esc(item.name || 'File')}</span><button type="button" class="att-x" data-v5-att-rm="${idx}"${tAttr} aria-label="Remove file">×</button></span>`;
    }).join('');
  };
  const attachLabel = (target = 'session') => `<label class="v5-att-btn" for="v5-file-picker" data-v5-attach="${esc(target)}" role="button" tabindex="0" aria-label="Attach pictures or files" title="Attach pictures or files">＋</label>`;
  const renderSessComposer = ({ active = true, fus = sessFollowUps, qs = sessQuotes, els = sessElements, atts = sessAttachments, draft = sessDraft, associatedTask = null } = {}) => {
    const attChips = renderAttChips(atts, 'session');
    const fuChips = (fus || []).map(fu => `<span class="v5-fu-chip" title="${esc(fu.title)}"><span>Follow up: ${esc(cleanLabel(fu.title))}</span><button type="button" data-v5-fu-rm="${fu.id}" aria-label="Remove follow-up">×</button></span>`).join('');
    const qChips = (qs || []).map((q, idx) => {
      const flat = String(q || '').replace(/\s+/g, ' ').trim();
      const short = flat.length > 34 ? `${flat.slice(0, 18)}…${flat.slice(-13)}` : flat;
      return `<span class="v5-fu-chip v5-q-chip" title="${esc(q)}"><span>“${esc(short)}”</span><button type="button" data-v5-q-rm="${idx}" aria-label="Remove quote">×</button></span>`;
    }).join('');
    const elChips = (els || []).map((el, idx) => `<span class="v5-fu-chip v5-el-chip" title="${esc([el.selector, el.url, el.text].filter(Boolean).join(' — '))}"><span>${esc(el.chip || '<element>')}</span><button type="button" data-v5-el-rm="${idx}" aria-label="Remove element">×</button></span>`).join('');
    const chipsRow = (fuChips || qChips || elChips || attChips) ? `<div class="v5-comp-chips">${fuChips}${qChips}${elChips}${attChips}</div>` : '';
    const fId = active ? 'id="v5-session-composer"' : 'data-v5-bg-comp="1"', inId = active ? 'id="v5-session-inp"' : '';
    const ph = associatedTask ? 'Reply about this task…' : 'Message this agent…';
    const assocAttr = associatedTask?.id ? ` data-v5-assoc-task="${associatedTask.id}"` : '';
    return `<div class="v5-composer-dock"${active ? '' : ' aria-hidden="true"'}><div class="v5-composer-dock-in"><form ${fId} class="v5-sess-comp"${assocAttr}>${chipsRow}<div class="v5-comp-row">${attachLabel('session')}<input ${inId} type="text" value="${esc(draft)}" placeholder="${esc(ph)}" aria-label="${esc(ph)}" autocomplete="off"><button type="submit" class="v5-send" data-primary="1" aria-label="Send message">${IC.send}</button></div></form></div></div>`;
  };
  const renderTaskDetailBody = (t, { aprHtml, outHtml, errRecHtml, outText = '' }) => {
    if (!t) return '<div class="v5-card v5-pad"><span class="v5-muted">Task not found.</span></div>';
    const hasPendingApr = Boolean(aprHtml || t.has_pending_approval);
    const hasStructured = Boolean(hasStructuredReviewFields(t.clarify) || outHtml.includes('id="structured-review"'));
    const delivHtml = renderInteractiveDeliverablesHtml(t, outText || t.outcome || '', esc);
    let rendered = delivHtml ? (outHtml.includes('class="task-ws-title"') ? outHtml.replace(/(<h2\s+class="task-ws-title"[^>]*>[\s\S]*?<\/h2>)/, `$1${delivHtml}`) : `${delivHtml}${outHtml}`) : outHtml;
    if (t.status === 'needs' && !hasStructured && !hasPendingApr) {
      if (isNeedsError(t)) {
        if (!rendered.includes('switchTaskProvider') && !rendered.includes('data-v5-task-resume')) {
          const rec = errRecHtml || `<div class="v5-acts" style="margin-top:10px"><button type="button" class="v5-pbtn" data-primary="1" data-v5-task-resume="${t.id}">Resume task</button></div>`;
          rendered += `<section class="v5-card v5-pad" style="margin-top:12px" aria-label="Recovery actions">${rec}</section>`;
        }
      } else {
        const decForm = `<form id="v5-decision-reply" class="v5-dec-form"><input id="v5-decision-inp" type="text" placeholder="Add a note or reply directly…" aria-label="Reply to decision" autocomplete="off"><button type="submit" class="v5-pbtn" data-primary="1">Send reply</button></form>`;
        rendered = rendered.includes('id="inline-decision"')
          ? rendered.replace(/(<section\s+id="inline-decision"[\s\S]*?)(<\/section>)/, `$1${decForm}$2`)
          : rendered + decForm;
      }
    }
    return `${aprHtml}${rendered}`;
  };
  const rpOpen = Boolean(rightPanel?.open);
  const rpToggleBtn = (subCnt = 0) => `<button type="button" class="v5-qbtn${rpOpen ? ' on' : ''}" data-v5-rpanel-toggle="1" aria-pressed="${rpOpen}" title="${rpOpen ? 'Hide inspector panel' : 'Open inspector panel'}">${IC.panel}<span>Panel${subCnt ? ` (${subCnt})` : ''}</span></button>`;
  const taskLimit = Number(ui.taskLimit) > 0 ? Number(ui.taskLimit) : 60;
  const moreTasksBtn = rem => rem > 0 ? `<button type="button" class="v5-srow" data-v5-more-tasks="1" style="color:var(--honey);font-size:var(--t-meta);font-weight:500">Show ${rem} more</button>` : '';

  let main = '', panelSubagents = sortSessionSubagents(agentSubagents);
  if (ui.route === 'new_session') {
    const folderDatalist = [...new Set(regProjs.map(p => String(p?.path || '').trim()).filter(Boolean))].map(p => `<option value="${esc(p)}">`).join('');
    const ctaLbl = String(newSessionFolder || '').trim() ? 'Create project and start' : 'Start session';
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur">New Session</span></div></div><div class="v5-canvas"><div style="margin-bottom:20px"><h1 class="v5-h1">New Session</h1></div><form id="v5-new-session-form" class="v5-card v5-pad v5-ns-form"><div class="v5-ns-field"><label class="v5-meta" for="v5-new-session-prompt">Prompt</label><textarea id="v5-new-session-prompt" class="sr-textarea" rows="4" placeholder="What would you like to work on?">${esc(newSessionDraft)}</textarea></div><div class="v5-ns-field"><label class="v5-meta" for="v5-new-session-folder">Dedicated folder path (makes this a Project)</label><input id="v5-new-session-folder" class="v5-in" type="text" list="v5-ns-folders" value="${esc(newSessionFolder)}" placeholder="/path/to/project" autocomplete="off" spellcheck="false"><datalist id="v5-ns-folders">${folderDatalist}</datalist></div><div class="v5-flex-sb"><span class="v5-meta">${String(newSessionFolder || '').trim() ? 'Will be saved under Projects' : 'Starts as a standalone Session'}</span><button type="submit" class="v5-pbtn" data-primary="1">${esc(ctaLbl)}</button></div></form></div>`;
  } else if (ui.route === 'home') {
    const waitFeed = [...aps.map(a => ({ id: a.id, tid: +a.task_id || 0, title: a.summary || a.task_title || a.target_app || 'Approval needed', wait: true, alert: false, meta: 'Approval' })), ...waitT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: true, alert: isNeedsError(t), meta: isNeedsError(t) ? 'Attention' : 'Waiting' }))];
    const projLabelFor = slug => projects.find(p => p.slug === slug)?.label || prettySlug(slug);
    const workFeed = workT.map(t => ({ id: t.id, tid: t.id, title: t.title || t.session_title, wait: false, alert: false, meta: projLabelFor(canonicalProjectSlug(t.project, regProjs)) }));
    const owners = tasks.filter(t => t && t.assignee === 'owner' && !['done', 'dropped'].includes(t.status));
    const waitRows = waitFeed.map(it => v5Row(it.title, `<span class="v5-exc${it.alert ? ' alert' : ''}">${esc(it.meta)}</span>`, it.tid ? `data-v5-task="${it.tid}"` : `data-v5-apr="${esc(it.id)}"`, esc, 'v5-row', `<span class="v5-dot${it.alert ? ' alert' : ' cobalt'}"></span>`)).join('');
    const actRows = (ui.homeAllAct ? workFeed : workFeed.slice(0, 8)).map(it => v5Row(it.title, `<span class="v5-meta">${esc(it.meta)}</span>`, `data-v5-task="${it.tid}"`, esc, 'v5-row', '<span class="v5-dot good"></span>')).join('');
    const dayRows = (ui.homeAllDay ? owners : owners.slice(0, 8)).map(x => ownerRowHtml(x, true)).join('');
    const waitSecHtml = waitFeed.length ? `<div style="margin-bottom:18px"><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Waiting on you</h2><span class="v5-meta v5-accent">${waitFeed.length}</span></div><div class="v5-col" style="gap:0">${waitRows}</div></div>` : '';
    main = `<div class="v5-canvas-wide"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">${esc(fmtDay(now))}</h1><span class="v5-muted">${waitCnt} waiting on you, ${workT.length} running</span></div>${(() => { const hc = renderAttChips(homeAttachments, "home"); return `<form id="v5-home-composer" class="v5-comp">${hc ? `<div class="v5-comp-chips">${hc}</div>` : ""}<div class="v5-comp-row">${attachLabel("home")}<input id="v5-compose-inp" type="text" value="${esc(homeDraft)}" placeholder="Ask or delegate anything…" aria-label="Ask or delegate anything" autocomplete="off"><button type="submit" class="v5-send" aria-label="Send request">${IC.send}</button></div></form>`; })()}${approvalBannerHtml ? `<div style="margin-bottom:20px">${approvalBannerHtml}</div>` : ''}<div class="v5-cols"><section>${waitSecHtml}<div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Active tasks</h2><span class="v5-meta">${workFeed.length}</span></div><div class="v5-col" style="gap:0">${actRows || '<div class="v5-muted" style="padding:10px 0">No active agent tasks right now.</div>'}</div>${workFeed.length > 8 ? `<button type="button" class="v5-link" data-v5-more-act="1" style="margin-top:8px">${ui.homeAllAct ? 'Show fewer' : `Show ${workFeed.length - 8} more`}</button>` : ''}</section><section><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Your tasks (${owners.length})</h2><button type="button" class="v5-link" data-v5-add-day="1">+ Add</button></div>${ui.addingDay ? '<form id="v5-add-day-form" class="v5-acts" style="margin-bottom:12px;width:100%"><input id="v5-add-day-inp" class="v5-in" style="flex:1" type="text" placeholder="Add a personal task…" aria-label="Add personal task"><button type="submit" class="v5-pbtn">Add task</button></form>' : ''}<div class="v5-col" style="gap:0">${dayRows || '<div class="v5-muted" style="padding:10px 0">No personal tasks yet.</div>'}</div>${owners.length > 8 ? `<button type="button" class="v5-link" data-v5-more-day="1" style="margin-top:8px">${ui.homeAllDay ? 'Show fewer' : `Show ${owners.length - 8} more`}</button>` : ''}</section></div></div>`;
  } else if (ui.route === 'project') {
    const p = projects.find(x => x.slug === activeProjSlug) || projects[0] || { slug: '', label: 'General', tasks: [], rep: null };
    const { agents, ownerTasks } = groupProjectAgents(p.tasks, regProjs);
    const actA = agents.filter(a => a.active > 0), waitA = agents.filter(a => a.waiting > 0), doneA = agents.filter(a => a.active === 0 && a.waiting === 0 && a.done > 0);
    const q = (ui.projQuery || '').trim().toLowerCase(), flt = ui.projFilter || 'active';
    const matchQ = a => !q || `${a.title} ${a.harness} ${a.tasks.map(t => `${t.title || ''} ${t.session_title || ''} ${t.outcome || ''} ${t.id}`).join(' ')}`.toLowerCase().includes(q);
    const shownAgents = (flt === 'waiting' ? waitA : flt === 'done' ? doneA : flt === 'all' ? agents : actA).filter(matchQ).slice(0, 80);
    const shownOwners = ownerTasks.filter(t => (flt === 'waiting' ? t.status === 'needs' : flt === 'done' ? t.status === 'done' : flt === 'all' ? true : t.status !== 'done') && (!q || `${t.title || ''} ${t.outcome || ''} ${t.id}`.toLowerCase().includes(q)));
    const shownTaskCount = shownAgents.reduce((n, a) => n + a.total, 0) + shownOwners.length;
    const summary = (shownAgents.length || shownOwners.length) ? `${shownAgents.length} ${shownAgents.length === 1 ? 'agent' : 'agents'}, ${shownTaskCount} ${shownTaskCount === 1 ? 'task' : 'tasks'}` : 'No agents';
    const agentMeta = a => {
      if (a.waiting > 0) return `<span class="v5-exc${a.hasError ? ' alert' : ''}">${esc(a.hasError ? 'Attention' : (a.waiting > 1 ? `${a.waiting} waiting` : 'Waiting'))}</span>`;
      if (a.working > 0) return `<span class="v5-meta">Running, ${a.total} ${a.total === 1 ? 'task' : 'tasks'}</span>`;
      const ag = agoS(now, a.latest);
      return `<span class="v5-meta">${a.total} ${a.total === 1 ? 'task' : 'tasks'}${ag ? `, ${esc(ag)}` : ''}</span>`;
    };
    const agentRow = a => v5Row(a.title, agentMeta(a), `data-v5-agent="${esc(a.key)}" data-v5-agent-task="${a.rep.id}"`, esc, 'v5-srow', `<span class="v5-dot${a.waiting > 0 ? (a.hasError ? ' alert' : ' cobalt') : (a.working === 0 && a.unreadDone > 0 ? ' good' : '')}"></span>`);
    const agentsSec = shownAgents.length
      ? `<section class="v5-grp"><div class="v5-card">${shownAgents.map(agentRow).join('')}</div></section>`
      : (!shownOwners.length ? '<div class="v5-card v5-pad"><span class="v5-muted">No agents in this filter.</span></div>' : '');
    const visOwners = shownOwners.slice(0, taskLimit);
    const ownerSec = shownOwners.length
      ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Owner tasks</h2><span class="v5-meta">${shownOwners.length}</span></div><div class="v5-card">${visOwners.map(ot => ownerRowHtml(ot, false)).join('')}${moreTasksBtn(shownOwners.length - visOwners.length)}</div></section>`
      : '';
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(p.label)}">${esc(p.label)}</span></div><div class="v5-acts">${v5Tabs([['active', `Active (${actA.length})`], ['waiting', `Waiting (${waitA.length})`], ['done', `Completed (${doneA.length})`], ['all', `All (${agents.length})`]], flt, 'data-v5-pfilt', esc)}</div></div><div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div><h1 class="v5-h1">${esc(p.label)}</h1><div class="v5-meta" style="margin-top:4px">${esc(summary)}</div></div><input id="v5-proj-q" class="v5-in" type="search" value="${esc(ui.projQuery || '')}" placeholder="Filter ${esc(p.label)}…" aria-label="Filter project agents"></div>${agentsSec}${ownerSec}</div>`;
  } else if (ui.route === 'agent') {
    const namedSlug = isNamedProject(resolvedAgent?.projectSlug || reqProjSlug) ? (resolvedAgent?.projectSlug || reqProjSlug) : '';
    if (namedSlug && !leadInfo) leadInfo = deriveProjectLead(namedSlug, state, agentSubagents);
    const agent = (namedSlug && leadInfo?.leadAgent) ? leadInfo.leadAgent : resolvedAgent;
    const projSlug = agent?.projectSlug || namedSlug || '', projMeta = regProjs.find(p => String(p?.slug || '').toLowerCase() === projSlug.toLowerCase()) || projects.find(p => p.slug === projSlug);
    const projLabel = projMeta?.name || projMeta?.title || projMeta?.label || leadInfo?.label || prettySlug(projSlug);
    const projDefaultNodes = projMeta?.default_nodes ?? projMeta?.defaultNodes ?? [];
    const openOwners = (leadInfo?.ownerTasks || []).filter(ot => ot.status !== 'done');
    const renderOwnersBlock = () => {
      if (!openOwners.length && !ui.addingProjOwner) return '';
      const addForm = ui.addingProjOwner ? '<form id="v5-add-proj-owner-form" class="v5-acts" style="margin-bottom:10px;width:100%"><input id="v5-add-proj-owner-inp" class="v5-in" style="flex:1" type="text" placeholder="Add a personal task…" aria-label="Add personal task"><button type="submit" class="v5-pbtn">Add task</button></form>' : '';
      return `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Your tasks</h2><div class="v5-acts"><span class="v5-meta">${openOwners.length}</span><button type="button" class="v5-link" data-v5-add-proj-owner="1">${ui.addingProjOwner ? 'Cancel' : '+ Add'}</button></div></div>${addForm}${openOwners.length ? `<div class="v5-card">${openOwners.map(ot => ownerRowHtml(ot, false)).join('')}</div>` : ''}</section>`;
    };
    if (!agent && namedSlug) {
      const rt = sessionRuntimeStatus(null, [], { vmConnected, defaultNodes: projDefaultNodes });
      const leadAttHtml = renderAttChips(leadAttachments, 'lead');
      const startComp = `<div class="v5-composer-dock"><div class="v5-composer-dock-in"><form id="v5-lead-start-composer" class="v5-sess-comp">${leadAttHtml ? `<div class="v5-comp-chips">${leadAttHtml}</div>` : ''}<div class="v5-comp-row">${attachLabel('lead')}<input id="v5-lead-start-inp" type="text" value="${esc(leadDraft)}" placeholder="Message ${esc(projLabel)} lead agent…" aria-label="Start lead agent" autocomplete="off"><button type="submit" class="v5-send" data-primary="1" aria-label="Send message">${IC.send}</button></div></form></div></div>`;
      main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(projLabel)}">${esc(projLabel)}</span>${runtimeBadgeHtml(rt, esc)}</div><div class="v5-acts">${rpToggleBtn(0)}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px"><div class="v5-flex-sb" style="margin-bottom:18px"><div><h1 class="v5-h1">${esc(projLabel)}</h1><div class="v5-sess-meta"><span class="v5-meta">Lead agent</span></div></div>${!openOwners.length && !ui.addingProjOwner ? '<button type="button" class="v5-link" data-v5-add-proj-owner="1">+ Your task</button>' : ''}</div><section class="v5-grp"><div class="v5-card v5-pad"><span class="v5-muted">No agent tasks in ${esc(projLabel)} yet.</span></div></section>${renderOwnersBlock()}</div></div>${startComp}</div>`;
    } else if (!agent) {
      main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur">Agent session</span></div></div><div class="v5-canvas"><div class="v5-card v5-pad"><span class="v5-muted">Agent session not found.</span></div></div>`;
    } else {
      const agentTasks = agent.tasks.filter(t => t.assignee !== 'owner');
      const tx = sessionTransferMeta(agent.rep), sortedSubs = namedSlug && leadInfo ? leadInfo.secondarySubagents : sortSessionSubagents(agentSubagents), runningSubs = sortedSubs.filter(isSubWorking);
      panelSubagents = sortedSubs;
      const tabItems = [['tasks', 'Tasks'], ['logs', 'Logs']];
      const aTab = ui.agentTab === 'logs' ? 'logs' : 'tasks';
      const rt = sessionRuntimeStatus(agent.rep, agentTasks, { activeSubsCount: runningSubs.length, vmConnected, defaultNodes: projDefaultNodes });
      const isTransferring = Boolean(Number(ui.transferringTaskId || 0) > 0 && agentTasks.some(x => +x.id === +ui.transferringTaskId));
      const txStatus = String(ui.transferStatusText || 'Transferring to Cloud…');
      const txBanner = isTransferring ? `<div class="v5-tx-banner" role="status" aria-live="polite"><i class="spin" aria-hidden="true"></i><span>${esc(txStatus)}</span></div>` : '';
      let body = '';
      if (aTab === 'tasks') {
        const metaTxt = agent.active > 0 && agent.done > 0 ? `${agent.harness}, ${agent.active} active, ${agent.done} completed` : `${agent.harness}, ${agentTasks.length} ${agentTasks.length === 1 ? 'task' : 'tasks'}`;
        const unreadDoneTasks = agentTasks.filter(t => t.status === 'done' && isPanelTaskUnread(t));
        const hasUnreadDone = Number(agent.unreadDone || 0) > 0 || unreadDoneTasks.length > 0 || (namedSlug && Number(projMeta?.unread_done_count || 0) > 0);
        const atf = ui.agentTaskFilter || 'all';
        const showFilter = agentTasks.length > 8 || unreadDoneTasks.length > 0;
        const shownTasks = !showFilter || atf === 'all' ? agentTasks : (atf === 'unread' ? unreadDoneTasks : (atf === 'waiting' ? agentTasks.filter(t => t.status === 'needs') : atf === 'done' ? agentTasks.filter(t => t.status === 'done') : agentTasks.filter(t => ACTIVE_AGENT_STATUSES.has(t.status))));
        const visTasks = shownTasks.slice(0, taskLimit);
        const filterTabs = [['active', `Active (${agent.active})`], ['waiting', `Waiting (${agent.waiting})`], ...(unreadDoneTasks.length ? [['unread', `Unread (${unreadDoneTasks.length})`]] : []), ['done', `Completed (${agent.done})`], ['all', `All (${agentTasks.length})`]];
        const filterCtrl = showFilter ? v5Tabs(filterTabs, atf, 'data-v5-atfilt', esc) : `<span class="v5-meta">${agentTasks.length}</span>`;
        const unreadAids = [...new Set(unreadDoneTasks.map(t => Number(t.agent_id || 0)).filter(n => n > 0))];
        const marAid = unreadAids.length === 1 ? unreadAids[0] : (unreadAids.length === 0 ? Number(agent.rep?.agent_id || 0) : 0);
        const markAllBtn = hasUnreadDone ? `<button type="button" class="v5-qbtn" data-v5-mark-all-read="1" data-v5-mar-proj="${esc(projSlug)}" data-v5-mar-agent="${marAid}">Mark all read</button>` : '';
        const addOwnerLink = namedSlug && !openOwners.length && !ui.addingProjOwner ? '<button type="button" class="v5-link" data-v5-add-proj-owner="1">+ Your task</button>' : '';
        const headerTitle = namedSlug ? projLabel : agent.title;
        body = `<div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:18px"><div><h1 class="v5-h1">${esc(headerTitle)}</h1><div class="v5-sess-meta"><span class="v5-meta">${esc(metaTxt)}</span></div></div>${addOwnerLink}</div>${txBanner}${approvalBannerHtml ? `<div style="margin-bottom:16px">${approvalBannerHtml}</div>` : ''}<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Agent tasks</h2><div class="v5-acts">${markAllBtn}${filterCtrl}</div></div><div class="v5-card">${visTasks.length ? `${visTasks.map(taskRowHtml).join('')}${moreTasksBtn(shownTasks.length - visTasks.length)}` : '<div class="v5-pad"><span class="v5-muted">No tasks in this filter.</span></div>'}</div></section>${renderOwnersBlock()}`;
      } else {
        body = `${txBanner}<div class="v5-card v5-pad v5-logs-wrap">${agentLogsHtml || '<span class="v5-muted">No log rows loaded yet.</span>'}</div>`;
      }
      const crumb = namedSlug
        ? `<button type="button" data-v5-route="home">Home</button><span>/</span><span class="v5-crumb-cur" title="${esc(projLabel)}">${esc(projLabel)}</span>`
        : `<button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-proj="${esc(projSlug)}" title="${esc(projLabel)}">${esc(projLabel)}</button><span>/</span><span class="v5-crumb-cur" title="${esc(agent.title)}">${esc(agent.title)}</span>`;
      const txBtnHtml = isTransferring
        ? `<button type="button" class="v5-qbtn on v5-tx-busy" data-v5-transfer="${+ui.transferringTaskId}" data-v5-target="hive" disabled aria-busy="true"><i class="spin" aria-hidden="true"></i><span>${esc(txStatus)}</span></button>`
        : (tx ? `<button type="button" class="v5-qbtn" data-v5-transfer="${tx.id}" data-v5-target="${tx.target}">${esc(tx.label)}</button>` : '');
      const composer = renderSessComposer({ active: !hasOverlay });
      main = `<div class="v5-sub-bar"><div class="v5-crumb">${crumb}${runtimeBadgeHtml(rt, esc)}</div><div class="v5-acts">${v5Tabs(tabItems, aTab, 'data-v5-atab-sess', esc)}${txBtnHtml}${rpToggleBtn(runningSubs.length)}</div></div><div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>`;
    }
  } else if (ui.route === 'task') {
    const t = tasks.find(x => +x.id === +ui.taskId);
    const agent = resolvedAgent, sKey = t ? sessionGroupKey(t) : '';
    const agentTitle = agent?.title || cleanLabel(t?.session_title || t?.title || 'Agent session');
    const agentRepId = agent?.rep?.id || t?.id || 0;
    const projSlug = agent?.projectSlug || canonicalProjectSlug(t?.project, regProjs), projMeta = regProjs.find(p => String(p?.slug || '').toLowerCase() === projSlug.toLowerCase()) || projects.find(p => p.slug === projSlug);
    const projLabel = projMeta?.name || projMeta?.title || projMeta?.label || prettySlug(projSlug);
    const rt = sessionRuntimeStatus(agent?.rep || t, agent?.tasks || (t ? [t] : []), { vmConnected, defaultNodes: projMeta?.default_nodes ?? projMeta?.defaultNodes });
    const body = renderTaskDetailBody(t, { aprHtml: approvalBannerHtml, outHtml: taskOutcomeHtml, errRecHtml: taskErrorRecoveryHtml, outText: taskOutcomeText });
    const agentCrumb = t && t.assignee !== 'owner' ? `<button type="button" data-v5-agent="${esc(sKey)}" data-v5-agent-task="${agentRepId}" title="${esc(agentTitle)}">${esc(agentTitle)}</button><span>/</span>` : '';
    const composer = agent ? renderSessComposer({ active: !hasOverlay, associatedTask: t && t.assignee !== 'owner' ? t : null }) : '';
    const content = composer
      ? `<div class="v5-agent-wrap"><div class="v5-agent-scroll"><div class="v5-canvas" style="padding-bottom:28px">${body}</div></div>${composer}</div>`
      : `<div class="v5-canvas">${body}</div>`;
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-proj="${esc(projSlug)}" title="${esc(projLabel)}">${esc(projLabel)}</button><span>/</span>${agentCrumb}<span class="v5-crumb-cur" title="${esc(t?.title || '')}">${esc(cleanLabel(t?.title || 'Task'))}</span>${runtimeBadgeHtml(rt, esc)}</div><div class="v5-acts">${rpToggleBtn(0)}</div></div>${content}`;
  } else if (ui.route === 'addons') {
    const tab = ui.addonsTab === 'marketplace' ? 'marketplace' : 'installed', list = tab === 'installed' ? apps : (market || []), have = new Set(apps.map(a => a.slug));
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Add-ons</h1>${v5Tabs([['installed', `Installed (${apps.length})`], ['marketplace', `Marketplace (${(market || []).length})`]], tab, 'data-v5-atab', esc)}</div><div class="v5-card">${list.length ? list.map(a => { const exp = ui.expKey === `a:${a.slug}`, inst = have.has(a.slug); return `<div class="v5-srow" data-v5-exp="a:${esc(a.slug)}" role="button" tabindex="0" title="${esc(a.title || a.slug)}"><span class="v5-trunc">${esc(cleanLabel(a.title || a.slug))}</span><span class="v5-acts" style="flex:none">${tab === 'marketplace' && !inst ? `<button type="button" class="v5-qbtn" data-v5-install="${esc(a.slug)}">Install</button>` : `<span class="v5-meta">${inst && tab === 'marketplace' ? 'Installed' : (a.kind === 'addon' ? 'Add-on' : 'Interface')}</span>`}<span class="v5-chev">${CHEV}</span></span></div>${exp ? `<div class="v5-exp"><div>${esc(a.description || 'Hive workspace interface.')}</div><div class="v5-acts" style="margin-top:10px">${inst ? `<a class="v5-qbtn" href="/app/${esc(a.slug)}" target="_blank" rel="noopener">Open add-on ↗</a>` : ''}<span class="v5-meta">${esc(a.slug)}</span></div></div>` : ''}`; }).join('') : `<div class="v5-pad"><span class="v5-muted">${tab === 'marketplace' && !market ? 'Loading marketplace…' : 'No add-ons yet.'}</span></div>`}</div></div>`;
  } else if (ui.route === 'view') {
    const v = views.find(x => x.id === ui.viewId) || views[0], q = (ui.viewQuery || '').trim().toLowerCase(), lens = ui.viewLens === 'table' ? 'table' : 'list', items = (v?.items || []).filter(o => !q || `${o.title || ''} ${o.summary || ''} ${o.scope || ''}`.toLowerCase().includes(q)), list = !items.length ? '<div class="v5-card v5-pad"><span class="v5-muted">No items in this view yet.</span></div>' : lens === 'table' ? `<div class="v5-card"><table class="v5-tbl"><thead><tr><th>Title</th><th>Kind</th><th>Updated</th></tr></thead><tbody>${items.slice(0, 60).map(o => `<tr data-v5-exp="o:${o.id}"><td>${esc(cleanLabel(o.title || o.kind))}</td><td style="color:var(--muted)">${esc(prettySlug(o.kind))}</td><td class="v5-meta">${esc(agoS(now, o.updated))}</td></tr>`).join('')}</tbody></table></div>` : `<div class="v5-card">${items.slice(0, 60).map(o => v5Row(o.title || o.kind, `<span class="v5-meta">${esc(o.scope || agoS(now, o.updated))}</span>`, `data-v5-exp="o:${o.id}"`, esc) + (ui.expKey === `o:${o.id}` ? `<div class="v5-exp">${esc(o.data?.text || o.summary || JSON.stringify(o.data || {}, null, 2))}</div>` : '')).join('')}</div>`;
    const viewTabsHtml = views.length ? `<div class="v5-view-tabs">${v5Tabs(views.map(x => [x.id, `${x.label} (${x.items.length})`]), v?.id || '', 'data-v5-view', esc)}</div>` : '';
    main = `<div class="v5-canvas">${viewTabsHtml}<div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><div class="v5-acts"><h1 class="v5-h1">${esc(v?.label || 'Knowledge')}</h1><span class="v5-meta">${items.length}</span></div><div class="v5-acts"><input id="v5-view-q" class="v5-in" type="search" value="${esc(ui.viewQuery || '')}" placeholder="Filter ${esc((v?.label || '').toLowerCase())}…" aria-label="Filter view">${v5Tabs([['list', 'List'], ['table', 'Table']], lens, 'data-v5-vlens', esc)}<button type="button" class="v5-qbtn" data-v5-add-obj="1">+ New</button></div></div>${ui.addingObj ? `<form id="v5-add-obj-form" class="v5-acts" style="margin-bottom:14px;width:100%"><input id="v5-add-obj-inp" class="v5-in" style="flex:1" type="text" placeholder="Add to ${esc(v?.label || 'Knowledge')}…" aria-label="New view item"><button type="submit" class="v5-pbtn">Create item</button></form>` : ''}${list}</div>`;
  } else if (ui.route === 'alwayson') {
    const pts = Array.from({ length: 7 }, (_, i) => { const d = 6 - i, s = now - (d + 1) * 864e5, e = now - d * 864e5; return { lbl: new Date(e).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }), val: tasks.filter(t => t.updated >= s && t.updated < e).length }; }), maxV = Math.max(5, ...pts.map(p => p.val)), cs = pts.map((p, i) => ({ ...p, x: 40 + (i / 6) * 520, y: 140 - (p.val / maxV) * 120 }));
    const watchCnt = alwaysOn.filter(a => a.status !== 'paused').length;
    const rows = alwaysOn.length
      ? alwaysOn.map(a => v5Row(a.name || a.id, `<span class="v5-meta">${esc(a.last_run_at ? agoS(now, a.last_run_at) : (a.status_label || a.status || 'Watching'))}</span>`, `data-v5-alwayson="${esc(a.id)}"`, esc, 'v5-srow', `<span class="v5-dot${a.status !== 'paused' ? ' good' : ''}"></span>`)).join('')
      : '<div class="v5-pad"><span class="v5-muted">No background monitors running.</span></div>';
    main = `<div class="v5-canvas"><div class="v5-flex-sb" style="flex-wrap:wrap;margin-bottom:22px"><h1 class="v5-h1">Always-On</h1><span class="v5-muted">${watchCnt} watching</span></div><div class="v5-card" style="margin-bottom:22px">${rows}</div><div class="v5-card v5-pad"><div class="v5-flex-sb" style="margin-bottom:10px"><h2 class="v5-h2">Tasks updated (7 days)</h2><span class="v5-meta">${pts.reduce((a, p) => a + p.val, 0)} total</span></div><svg viewBox="0 0 600 166" style="width:100%;height:166px;display:block" role="img" aria-label="7 day tasks chart"><line x1="40" y1="20" x2="560" y2="20" stroke="#23262f"/><line x1="40" y1="140" x2="560" y2="140" stroke="#353a47"/><polyline points="${cs.map(c => `${c.x.toFixed(1)},${c.y.toFixed(1)}`).join(' ')}" fill="none" stroke="#5b9bf8" stroke-width="1.6"/>${cs.map(c => `<rect x="${(c.x - 3.5).toFixed(1)}" y="${(c.y - 3.5).toFixed(1)}" width="7" height="7" fill="#5b9bf8"/><text x="${c.x.toFixed(1)}" y="158" text-anchor="middle" fill="#6b7280" font-size="12" font-family="Inter,sans-serif">${esc(c.lbl)}</text>`).join('')}</svg></div></div>`;
  } else if (ui.route === 'alwayson_agent') {
    const aid = ui.alwaysOnId || 'orchestrator';
    const a = alwaysOn.find(x => x.id === aid) || { id: aid, name: aid === 'orchestrator' ? 'Orchestrator' : (aid === 'continuous_indexer' ? 'Index My Life (Continuous)' : (aid === 'consolidation_manager' ? 'Consolidation Manager' : aid)), status: 'watching', status_label: 'Watching', summary: '' };
    const stLbl = a.status_label || a.status || 'Watching';
    const isPaused = a.status === 'paused', isBusy = ['working', 'consolidating', 'indexing'].includes(a.status);
    let topActs = `<span class="v5-meta"><span class="v5-dot${isPaused ? '' : (isBusy ? ' cobalt' : ' good')}" style="display:inline-block;margin-right:6px"></span>${esc(stLbl)}</span>`;
    let detailHtml = '';
    if (aid === 'consolidation_manager') {
      topActs += `<button type="button" class="v5-pbtn" data-v5-run-consolidation="1">Run now</button>`;
      const hist = Array.isArray(a.history) ? a.history : [];
      detailHtml = `<div class="v5-grid3" style="margin-bottom:20px"><div class="v5-card v5-pad"><div class="v5-meta">Pending events</div><div class="v5-h2" style="margin-top:4px">${Number(a.pending_events || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Open decisions</div><div class="v5-h2" style="margin-top:4px">${Number(a.open_decisions || 0)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Last run</div><div class="v5-h2" style="margin-top:4px">${esc(a.last_run_at ? agoS(now, a.last_run_at) : 'Not yet')}</div></div></div><section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Recent passes</h2><button type="button" class="v5-link" data-v5-view="knowledge">Open Knowledge Base</button></div><div class="v5-card">${hist.length ? hist.map(h => `<div class="v5-srow"><span class="v5-dot${h.llm_error ? ' alert' : ' good'}"></span><span class="v5-trunc">${esc(cleanLabel(h.summary_text || 'Consolidation pass'))}</span><span class="v5-meta">${esc(h.at ? agoS(now, h.at) : '')}</span></div>`).join('') : '<div class="v5-pad"><span class="v5-muted">No consolidation passes recorded yet.</span></div>'}</div></section>`;
    } else if (aid === 'continuous_indexer') {
      const enabled = a.enabled !== undefined ? Boolean(a.enabled) : !isPaused;
      topActs += `<button type="button" class="v5-qbtn" data-v5-toggle-index-life="${enabled ? '0' : '1'}">${enabled ? 'Pause' : 'Resume'}</button><button type="button" class="v5-pbtn" data-v5-run-index-sync="1">Run sync</button>`;
      const gaps = Array.isArray(a.gaps) ? a.gaps : [], runs = Array.isArray(a.recent_runs) ? a.recent_runs : [];
      const gapsSec = gaps.length ? `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Open index gaps</h2><span class="v5-meta">${gaps.length}</span></div><div class="v5-card">${gaps.map(g => `<div class="v5-srow"><span class="v5-dot cobalt"></span><span class="v5-trunc">${esc(cleanLabel(g.summary || g.scope || 'Gap'))}</span><span class="v5-meta">${esc(g.updated ? agoS(now, g.updated) : '')}</span></div>`).join('')}</div></section>` : '';
      detailHtml = `<div class="v5-grid3" style="margin-bottom:20px"><div class="v5-card v5-pad"><div class="v5-meta">Status</div><div class="v5-h2" style="margin-top:4px">${enabled ? 'Enabled' : 'Paused'}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Open gaps</div><div class="v5-h2" style="margin-top:4px">${Number(a.open_gaps || gaps.length)}</div></div><div class="v5-card v5-pad"><div class="v5-meta">Last run</div><div class="v5-h2" style="margin-top:4px">${esc(a.last_run_at ? agoS(now, a.last_run_at) : 'Not yet')}</div></div></div>${gapsSec}<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Recent runs</h2>${a.active_task_id ? `<button type="button" class="v5-link" data-v5-task="${a.active_task_id}">Inspect active run</button>` : `<span class="v5-meta">${runs.length}</span>`}</div><div class="v5-card">${runs.length ? runs.map(r => v5Row(r.title || 'Index My Life run', `<span class="v5-meta">${esc(r.updated ? agoS(now, r.updated) : (r.status || ''))}</span>`, r.id ? `data-v5-task="${r.id}"` : '', esc, 'v5-srow', `<span class="v5-dot${r.status === 'working' ? ' cobalt' : (r.status === 'done' ? ' good' : '')}"></span>`)).join('') : '<div class="v5-pad"><span class="v5-muted">No indexing runs recorded yet.</span></div>'}</div></section>`;
    } else {
      topActs += `<button type="button" class="v5-qbtn" data-v5-orch-refresh="1">Refresh</button>`;
      detailHtml = `<section class="v5-grp"><div class="v5-grp-hd v5-flex-sb"><h2 class="v5-h2">Orchestrator logs</h2></div><div class="v5-card v5-pad v5-logs-wrap">${orchestratorLogsHtml || '<span class="v5-muted">Loading orchestrator activity…</span>'}</div></section>`;
    }
    main = `<div class="v5-sub-bar"><div class="v5-crumb"><button type="button" data-v5-route="home">Home</button><span>/</span><button type="button" data-v5-route="alwayson">Always-On</button><span>/</span><span class="v5-crumb-cur">${esc(a.name || aid)}</span></div><div class="v5-acts">${topActs}</div></div><div class="v5-canvas"><div style="margin-bottom:20px"><h1 class="v5-h1">${esc(a.name || aid)}</h1><div class="v5-muted" style="margin-top:6px">${esc(cleanLabel(a.summary || 'Monitoring workspace state'))}</div></div>${detailHtml}</div>`;
  }
  let taskOverlayHtml = '';
  if (hasOverlay) {
    const ovT = tasks.find(x => +x.id === +ui.overlayTaskId);
    const ovTitle = cleanLabel(ovT?.title || ovT?.session_title || 'Task');
    const ovSlug = canonicalProjectSlug(ovT?.project, regProjs);
    const ovAgent = ovT && ovT.assignee !== 'owner'
      ? (allAgents.find(a => a.key === sessionGroupKey(ovT)) || (isNamedProject(ovSlug) ? deriveProjectLead(ovSlug, state).leadAgent : null))
      : null;
    const ovBody = `<div class="v5-task-ov-inner">${renderTaskDetailBody(ovT, { aprHtml: overlayApprovalHtml || '', outHtml: overlayOutcomeHtml ?? taskOutcomeHtml, errRecHtml: overlayErrorRecoveryHtml || taskErrorRecoveryHtml, outText: overlayOutcomeText })}</div>`;
    const ovComp = ovT && ovT.assignee !== 'owner' && ovAgent
      ? renderSessComposer({ active: true, fus: overlayFollowUps ?? sessFollowUps, qs: overlayQuotes ?? sessQuotes, els: overlayElements ?? sessElements, atts: overlayAttachments ?? sessAttachments, draft: overlayDraft ?? sessDraft, associatedTask: ovT })
      : '';
    const ovOwnerAct = ovT && ovT.assignee === 'owner' && ovT.status !== 'done'
      ? `<button type="button" class="v5-qbtn" data-v5-owner-done="${ovT.id}">Mark complete</button>`
      : '';
    taskOverlayHtml = `<div id="v5-task-overlay" class="v5-backdrop v5-task-backdrop" data-v5-close-task-overlay="backdrop" role="dialog" aria-modal="true" aria-label="${esc(ovTitle)}"><div class="v5-modal v5-task-modal"><header class="v5-task-ov-head"><div class="v5-task-ov-title">${ovT ? `<span class="${taskRowDotClass(ovT)}"></span>` : ''}<span class="v5-trunc" title="${esc(ovTitle)}">${esc(ovTitle)}</span></div><div class="v5-acts" style="flex:none">${ovOwnerAct}<button type="button" class="v5-qbtn v5-ov-close" data-v5-close-task-overlay="btn" aria-label="Close task overlay" title="Close (Esc)"><span aria-hidden="true">×</span><kbd class="v5-kbd">Esc</kbd></button></div></header><div class="v5-task-ov-body">${ovBody}</div>${ovComp}</div></div>`;
  }
  const rightPanelHtml = renderRightPanelHtml({ ...(rightPanel || {}), subagents: panelSubagents, openSubId: ui.openSubId || '', openSubTranscript, projectSlug: rightPanel?.projectSlug || activeProjSlug, now, renderMd, esc });
  const ctx = ui.ctxMenu;
  const ctxMenuHtml = ctx ? (() => {
    const canPause = ctx.status === 'working' || ctx.status === 'open';
    const hasTask = Number(ctx.taskId || 0) > 0;
    const x = Math.max(8, Math.round(Number(ctx.x) || 12)), y = Math.max(8, Math.round(Number(ctx.y) || 12));
    return `<div class="v5-ctx-scrim" data-v5-ctx-close="backdrop"></div><div id="v5-ctx-menu" class="v5-ctx-menu" role="menu" aria-label="Session actions" style="left:${x}px;top:${y}px">${hasTask ? `<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="${canPause ? 'pause' : 'resume'}">${canPause ? 'Pause session' : 'Resume session'}</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="pin">${ctx.pinned ? 'Unpin from Home' : 'Pin to Home'}</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="rename">Rename session…</button>` : ''}${!ctx.hasFolder && hasTask ? '<button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="assign-folder">Assign folder → Project…</button>' : ''}${hasTask ? '<div class="v5-ctx-sep"></div><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-mac">Run Local on Mac</button><button type="button" class="v5-ctx-item" role="menuitem" data-v5-ctx-act="handoff-vm">Hand off to Cloud VM</button><div class="v5-ctx-sep"></div><button type="button" class="v5-ctx-item danger" role="menuitem" data-v5-ctx-act="retire">Retire session…</button>' : '<div class="v5-rgrp-hd">No active session yet</div>'}</div>`;
  })() : '';
  const modal = ui.settingsOpen ? `<div class="v5-backdrop" data-v5-close-modal="backdrop" role="dialog" aria-modal="true" aria-label="Settings"><div class="v5-modal"><div class="v5-modal-head v5-flex-sb"><span class="v5-h2">Settings</span><div class="v5-acts"><button type="button" class="v5-qbtn" data-v5-close-modal="btn">Esc</button></div></div><div class="v5-modal-body">${settingsBodyHtml}</div></div></div>` : '';
  const toast = ui.toast ? `<div class="v5-toast" role="status"><div class="v5-flex-sb"><span class="v5-h2">${esc(ui.toast.title)}</span><button type="button" class="v5-qbtn" data-v5-toast-close="1">Dismiss</button></div>${ui.toast.detail ? `<div class="v5-muted">${esc(ui.toast.detail)}</div>` : ''}${ui.toast.cmd ? `<div class="v5-cmd">${esc(ui.toast.cmd)}</div>` : ''}<div class="v5-acts">${ui.toast.cmd ? '<button type="button" class="v5-pbtn" data-v5-copy-toast="1">Copy command</button>' : ''}${ui.toast.taskId ? `<button type="button" class="v5-qbtn" data-v5-agent-task="${ui.toast.taskId}">Open session</button>` : ''}</div></div>` : '';
  return `<div class="v5-shell${ui.drawerOpen ? ' drawer-open' : ''}${rpOpen ? ' rpanel-open' : ''}"><div class="v5-mob-bar"><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-drawer="1" aria-label="Open navigation">Menu</button><button type="button" class="v5-brand" data-v5-route="home"><img src="icon.png" alt=""><span>Hive</span></button><button type="button" class="v5-qbtn" style="min-height:36px" data-v5-cmd="1" aria-label="Search">⌘K</button></div><div class="v5-scrim" data-v5-drawer="0"></div>${rail}<div id="v5-main" class="v5-main">${main}</div>${rightPanelHtml}</div><div id="v5-overlay-slot">${taskOverlayHtml}</div><div id="v5-ctx-slot">${ctxMenuHtml}</div>${modal}${toast}`;
}

export function createCalmRailV5Controller(deps) {
  let market = null, root = null, filePicker = null, activeAttachTarget = 'session', markedVisitTaskId = 0, lastShellKey = '', lastOverlayKey = '', lastTaskLimitKey = '', pendingLogsBottomKey = '', logsPinnedBottom = true, lastRenderedShellHtml = '', patchCache = new Map();
  const sessionLogs = new Map(), sessionSubs = new Map(), sessionLoading = new Set(), subTranscripts = new Map();
  let orchestratorLogs = [], orchestratorLoading = false, newSessionDraft = '', newSessionFolder = '';
  const sessDrafts = new Map(), sessFiles = new Map(), sessFollowUps = new Map(), sessQuotes = new Map(), sessElements = new Map();
  const ui = { route: 'home', railTab: 'projects', projectSlug: '', projFilter: 'active', projQuery: '', agentKey: '', agentRepId: 0, agentTab: 'tasks', agentTaskFilter: 'all', taskLimit: 60, openSubId: '', taskId: 0, overlayTaskId: 0, alwaysOnId: '', viewId: 'notes', viewLens: 'list', viewQuery: '', addonsTab: 'installed', expKey: '', openAprId: '', homeAllAct: false, homeAllDay: false, addingDay: false, addingProjOwner: false, editingOwnerId: 0, addingObj: false, showQuiet: false, settingsOpen: false, drawerOpen: false, ctxMenu: null, transferringTaskId: 0, transferStatusText: '', toast: null };
  const getActiveProject = () => {
    const a = findAgent();
    return String(a?.projectSlug || ui.projectSlug || '').trim();
  };
  const getProjectBaseDir = slug => {
    const sl = String(slug || getActiveProject() || '').trim().toLowerCase();
    const p = sl ? (deps.getState?.()?.projects || []).find(x => String(x?.slug || '').toLowerCase() === sl) : null;
    return String(p?.path || p?.vm_path || '').trim();
  };
  const rightPanel = createRightPanelController({
    api: deps.api,
    getProjectSlug: getActiveProject,
    getBaseDir: getProjectBaseDir,
    openLightbox: deps.openLightbox,
    onOpenInteractive: () => { if (ui.overlayTaskId) closeTaskOverlay(); },
    onElementPicked: picked => {
      const a = findAgent();
      if (!a) return;
      const list = sessElements.get(a.key) || [];
      list.push(picked);
      sessElements.set(a.key, list);
      setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
    },
    onRender: force => render(force),
    onToast: t => { ui.toast = t; render(true); },
  });

  let rootBound = false;
  const attachKeyFor = (target = activeAttachTarget) => {
    if (target === 'home') return '__home__';
    if (target === 'lead') return `__lead__:${ui.projectSlug || ''}`;
    return findAgent()?.key || '';
  };
  const ensureFilePicker = () => {
    if (typeof document === 'undefined' || typeof document.createElement !== 'function') return null;
    if (filePicker && filePicker.isConnected) return filePicker;
    filePicker = document.getElementById?.('v5-file-picker') || null;
    if (!filePicker) {
      filePicker = document.createElement('input');
      filePicker.id = 'v5-file-picker';
      filePicker.type = 'file';
      filePicker.multiple = true;
      filePicker.setAttribute?.('aria-hidden', 'true');
      filePicker.tabIndex = -1;
      if (filePicker.style) Object.assign(filePicker.style, { position: 'fixed', left: '-9999px', top: '0', width: '1px', height: '1px', opacity: '0', pointerEvents: 'none' });
      document.body?.append?.(filePicker);
    }
    if (!filePicker._v5Bound) {
      filePicker._v5Bound = true;
      filePicker.addEventListener?.('change', () => {
        const picked = filePicker.files?.length ? [...filePicker.files] : [];
        const key = attachKeyFor(activeAttachTarget);
        if (key && picked.length) addSessionFiles(key, picked);
        try { filePicker.value = ''; } catch {}
      });
    }
    return filePicker;
  };
  const ensureRoot = () => { if (typeof document === 'undefined') return null; root ||= document.getElementById('v5-root'); if (!root) { root = document.createElement('div'); root.id = 'v5-root'; document.body.append(root); } ensureFilePicker(); if (root && !rootBound) { rootBound = true; bindRoot(); } return root; };
  const applyBody = () => { if (typeof document === 'undefined') return; document.body.classList.add('v5-on'); const r = ensureRoot(); if (r) r.hidden = false; };
  const setHash = h => { try { history.replaceState(null, '', h); } catch {} };
  const activeTaskId = () => Number(ui.overlayTaskId || (ui.route === 'task' ? ui.taskId : 0) || 0);
  const isLogsView = () => ui.route === 'agent' && ui.agentTab === 'logs';
  const scrollElForLogs = () => root?.querySelector('.v5-agent-scroll') || root?.querySelector('#v5-main');
  const hasLoadedLogsContent = () => {
    if (ui.route === 'agent' && ui.agentTab === 'logs') { const a = findAgent(); return Boolean(a && (sessionLogs.get(a.key) || []).length > 0); }
    return false;
  };
  const snapLogsToBottom = el => {
    if (!el) return;
    el.scrollTop = el.scrollHeight;
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => { if (el.isConnected && isLogsView() && (logsPinnedBottom || pendingLogsBottomKey)) el.scrollTop = el.scrollHeight; });
    }
  };
  const findAgent = (key = ui.agentKey, repId = ui.agentRepId) => {
    const st = deps.getState?.() || {}, list = deriveProjectAgents(st.tasks || [], st.projects || []);
    if (ui.overlayTaskId && !key && !repId) {
      const ovT = (st.tasks || []).find(x => +x.id === +ui.overlayTaskId);
      if (ovT && ovT.assignee !== 'owner') {
        const hit = list.find(a => a.key === sessionGroupKey(ovT)) || list.find(a => a.tasks.some(x => +x.id === +ui.overlayTaskId));
        if (hit) return hit;
        const sl = canonicalProjectSlug(ovT.project, st.projects || []);
        if (isNamedProject(sl)) { const la = deriveProjectLead(sl, st).leadAgent; if (la) return la; }
      }
    }
    return (key && list.find(a => a.key === key))
      || (repId ? list.find(a => a.tasks.some(x => +x.id === +repId)) : null)
      || (ui.route === 'agent' && isNamedProject(ui.projectSlug) ? deriveProjectLead(ui.projectSlug, st).leadAgent : null)
      || (ui.route === 'task' && ui.taskId ? list.find(a => a.tasks.some(x => +x.id === +ui.taskId)) : null)
      || null;
  };
  const leaveTaskId = (id, nextId = 0) => { const num = +id || 0; if (num && num !== +nextId) { deps.markTaskReadOnLeave?.(num); if (markedVisitTaskId === num) markedVisitTaskId = 0; } };
  const leaveCurrentTask = (nextTaskId = 0) => { if (ui.overlayTaskId) { leaveTaskId(ui.overlayTaskId, nextTaskId); ui.overlayTaskId = 0; } if (ui.route === 'task' && ui.taskId) leaveTaskId(ui.taskId, nextTaskId); };
  const markVisitReadIfNeeded = id => { const num = +id || 0; if (!num || markedVisitTaskId === num || !deps.byId?.().has(num)) return; markedVisitTaskId = num; deps.markTaskRead?.(num); };
  const buildHash = () => {
    if (ui.overlayTaskId > 0) return `#task=${ui.overlayTaskId}`;
    const p = new URLSearchParams();
    let base = '#';
    if (ui.route === 'task' && ui.taskId) base = `#task=${ui.taskId}`;
    else if (ui.route === 'agent') {
      base = isNamedProject(ui.projectSlug) ? `#project/${encodeURIComponent(ui.projectSlug)}` : `#agent/${encodeURIComponent(ui.agentKey || '')}`;
      if (ui.agentTab === 'logs') p.set('tab', 'logs');
      if (ui.openSubId) p.set('sub', ui.openSubId);
    } else if (ui.route === 'project') base = `#project/${encodeURIComponent(ui.projectSlug || 'general')}`;
    else if (ui.route === 'view') base = `#view/${encodeURIComponent(ui.viewId || 'notes')}`;
    else if (ui.route === 'alwayson_agent') base = `#alwayson/${encodeURIComponent(ui.alwaysOnId || 'orchestrator')}`;
    else if (ui.route !== 'home') base = `#${ui.route}`;
    const qs = p.toString();
    return qs ? `${base}?${qs}` : base;
  };
  const getMergedSubs = a => !a ? [] : (isNamedProject(a.projectSlug) ? deriveProjectLead(a.projectSlug, deps.getState?.() || {}, sessionSubs.get(a.key) || []).secondarySubagents : sortSessionSubagents(sessionSubs.get(a.key) || []));

  const loadSessionData = (key, repId, force = false) => {
    const id = Number(repId) || Number(findAgent(key)?.rep?.id || 0);
    if (!id || !key || sessionLoading.has(key)) return;
    const prevRows = sessionLogs.get(key) || [];
    if (!force && prevRows.length > 0 && sessionSubs.has(key)) return;
    const after = prevRows.length ? (Number(prevRows.at(-1)?.id) || 0) : 0;
    sessionLoading.add(key);
    deps.api(`/api/tasks/${id}?session=1&after=${after}`).then(r => {
      if (Array.isArray(r?.log)) {
        const cur = sessionLogs.get(key) || [], seen = new Set(cur.map(x => x.id));
        const merged = after > 0 ? [...cur, ...r.log.filter(x => !seen.has(x.id))] : r.log;
        if (r?.delivery_state) reconcileLogDelivery(merged, r.delivery_state);
        sessionLogs.set(key, merged);
      } else if (!sessionLogs.has(key)) sessionLogs.set(key, []);
      else if (r?.delivery_state) reconcileLogDelivery(sessionLogs.get(key), r.delivery_state);
      if (Array.isArray(r?.subagents)) sessionSubs.set(key, sortSessionSubagents(r.subagents));
      else if (!sessionSubs.has(key)) sessionSubs.set(key, []);
      render(false);
    }).catch(() => {}).finally(() => { sessionLoading.delete(key); });
  };

  const loadSubTranscript = (key, repId, subId, subObj = null) => {
    const id = Number(repId) || Number(findAgent(key)?.rep?.id || 0);
    if (!id || !subId) return;
    const ck = `${key}:${subId}`, prev = subTranscripts.get(ck);
    subTranscripts.set(ck, { loading: !prev?.rows?.length, name: subObj?.name || prev?.name || 'Subagent', rows: prev?.rows || [], subagent: subObj || prev?.subagent || null });
    render(true);
    deps.api(`/api/tasks/${id}/subagent/${encodeURIComponent(subId)}`).then(r => {
      const sub = r?.subagent || subObj || prev?.subagent || {};
      const rows = Array.isArray(r?.log) ? r.log : [];
      subTranscripts.set(ck, { loading: false, name: sub.name || prev?.name || 'Subagent', rows, subagent: sub });
      render(true);
    }).catch(e => {
      subTranscripts.set(ck, { loading: false, name: subObj?.name || 'Subagent', rows: [{ id: 1, who: 'agent', text: e.message || 'Could not load subagent transcript.' }], subagent: subObj });
      render(true);
    });
  };

  const parseHash = () => {
    const h = String(globalThis.location?.hash || ''), [baseHash, qs = ''] = h.split('?'), params = new URLSearchParams(qs);
    const tm = baseHash.match(/(?:^#|&)task[=/](\d+)/), am = baseHash.match(/^#agent\/([^?&/]+)/), sm = baseHash.match(/(?:^#|&)session[=/](\d+)/), pm = baseHash.match(/^#project\/([^?&/]+)/), vm = baseHash.match(/^#view\/([^?&/]+)/);
    const ovTid = Number(params.get('task') || 0);
    ui.overlayTaskId = !tm && ovTid > 0 ? ovTid : 0;
    if (tm) { ui.route = 'task'; ui.taskId = +tm[1]; }
    else if (am) {
      ui.route = 'agent'; ui.agentKey = decodeURIComponent(am[1]); ui.agentRepId = 0; ui.projectSlug = '';
      ui.agentTab = params.get('tab') === 'logs' ? 'logs' : 'tasks';
      ui.openSubId = params.get('sub') || '';
      if (ui.openSubId) rightPanel.setOpen(true, 'subagents');
    }
    else if (sm) {
      ui.route = 'agent'; ui.agentRepId = +sm[1]; ui.projectSlug = '';
      const t = deps.byId?.().get(+sm[1]); ui.agentKey = t ? sessionGroupKey(t) : '';
      ui.agentTab = params.get('tab') === 'logs' ? 'logs' : 'tasks';
      ui.openSubId = '';
    }
    else if (pm) {
      const raw = decodeURIComponent(pm[1]), slug = raw === 'general' ? '' : canonicalProjectSlug(raw, deps.getState?.()?.projects || []);
      ui.projectSlug = slug;
      if (isNamedProject(slug)) {
        const lead = deriveProjectLead(slug, deps.getState?.() || {});
        ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = lead.leadAgent?.rep?.id || 0;
        ui.agentTab = params.get('tab') === 'logs' ? 'logs' : 'tasks';
        ui.openSubId = params.get('sub') || '';
        if (ui.openSubId) rightPanel.setOpen(true, 'subagents');
      } else {
        ui.route = 'project';
      }
    }
    else if (vm) { ui.route = 'view'; ui.viewId = decodeURIComponent(vm[1]); }
    else if (baseHash === '#new_session') ui.route = 'new_session';
    else if (baseHash === '#addons') ui.route = 'addons';
    else if (baseHash.startsWith('#alwayson/')) { ui.route = 'alwayson_agent'; ui.alwaysOnId = decodeURIComponent(baseHash.slice('#alwayson/'.length)); }
    else if (baseHash === '#alwayson') { ui.route = 'alwayson'; ui.alwaysOnId = ''; }
    else if (!baseHash || baseHash === '#') ui.route = 'home';
  };

  const loadTask = id => {
    deps.fetchOutcome?.(id);
    const t = deps.byId?.().get(+id);
    if (t && t.assignee !== 'owner') loadSessionData(sessionGroupKey(t), t.id, false);
  };
  const loadMarket = () => { if (!market) deps.api('/api/addons/marketplace').then(r => { market = r?.addons || []; render(); }).catch(() => { market = []; }); };
  const loadOrchestratorLogs = () => {
    if (orchestratorLoading) return;
    orchestratorLoading = true;
    deps.api('/api/chat?id=0').then(r => {
      orchestratorLogs = Array.isArray(r?.log) ? r.log : [];
      render(true);
    }).catch(() => {}).finally(() => { orchestratorLoading = false; });
  };

  const openProject = rawSlug => {
    leaveCurrentTask();
    const st = deps.getState?.() || {}, canon = canonicalProjectSlug(rawSlug, st.projects || []);
    ui.projectSlug = canon; ui.projQuery = ''; ui.taskLimit = 60; ui.drawerOpen = false; ui.addingProjOwner = false; ui.editingOwnerId = 0; ui.ctxMenu = null;
    if (isNamedProject(canon)) {
      const lead = deriveProjectLead(canon, st);
      ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = Number(lead.leadAgent?.rep?.id || 0);
      ui.agentTab = 'tasks'; ui.agentTaskFilter = 'all'; ui.openSubId = '';
      setHash(buildHash());
      if (lead.leadAgent) loadSessionData(lead.leadAgent.key, lead.leadAgent.rep.id, true);
    } else {
      const proj = deriveProjects(st).find(p => p.slug === canon);
      ui.projFilter = (proj?.active > 0) ? 'active' : ((proj?.waiting > 0) ? 'waiting' : 'all');
      ui.route = 'project';
      setHash(buildHash());
    }
    rightPanel.syncProject(canon);
    render(true);
  };

  const openAgent = (key, repId = 0, tab = 'tasks', subId = '') => {
    const a = findAgent(key, repId);
    const k = a?.key || key;
    if (!k) return;
    leaveCurrentTask();
    ui.route = 'agent'; ui.agentKey = k; ui.agentRepId = Number(a?.rep?.id || repId || 0);
    ui.agentTab = tab === 'logs' ? 'logs' : 'tasks';
    ui.agentTaskFilter = 'all'; ui.taskLimit = 60; ui.openSubId = subId || ''; ui.drawerOpen = false; ui.addingProjOwner = false; ui.editingOwnerId = 0; ui.ctxMenu = null;
    if (a) ui.projectSlug = a.projectSlug;
    setHash(buildHash());
    loadSessionData(k, ui.agentRepId, true);
    if (ui.openSubId) {
      rightPanel.setOpen(true, 'subagents');
      const s = getMergedSubs(a).find(x => String(x.id) === String(ui.openSubId));
      loadSubTranscript(k, ui.agentRepId, ui.openSubId, s);
    }
    rightPanel.syncProject(ui.projectSlug);
    render(true);
  };

  const openAgentForTask = (id, tab = 'tasks') => {
    const t = deps.byId?.().get(+id);
    if (!t) { leaveCurrentTask(); ui.route = 'agent'; ui.agentRepId = +id; ui.agentKey = ''; ui.projectSlug = ''; ui.agentTab = tab === 'logs' ? 'logs' : 'tasks'; ui.openSubId = ''; setHash(`#session=${+id}`); loadSessionData(`t:${+id}`, +id, true); return render(true); }
    if (t.assignee === 'owner') return openTaskOverlay(t.id);
    const canon = canonicalProjectSlug(t.project, deps.getState?.()?.projects || []);
    if (isNamedProject(canon)) {
      const lead = deriveProjectLead(canon, deps.getState?.() || {});
      if (lead.leadAgent) return openAgent(lead.leadAgent.key, lead.leadAgent.rep.id, tab);
    }
    return openAgent(sessionGroupKey(t), t.id, tab);
  };

  const openTaskOverlay = id => {
    const num = +id || 0;
    if (!num) return;
    if (ui.overlayTaskId && +ui.overlayTaskId !== num) leaveTaskId(ui.overlayTaskId, num);
    ui.overlayTaskId = num; ui.drawerOpen = false; ui.ctxMenu = null;
    if (markedVisitTaskId === num) markedVisitTaskId = 0;
    setHash(buildHash());
    markVisitReadIfNeeded(num);
    loadTask(num);
    render(true, { overlayOnly: true });
  };

  const closeTaskOverlay = () => {
    if (!ui.overlayTaskId) return;
    const prevId = ui.overlayTaskId;
    leaveTaskId(prevId, 0);
    ui.overlayTaskId = 0;
    setHash(buildHash());
    render(true, { overlayOnly: true });
  };

  const openTask = id => {
    const num = +id || 0;
    if (!num) return;
    if (ui.route === 'task') {
      leaveTaskId(ui.taskId, num);
      const t = deps.byId().get(num);
      ui.taskId = num; ui.drawerOpen = false;
      if (t) {
        ui.projectSlug = canonicalProjectSlug(t.project, deps.getState()?.projects || []);
        if (t.assignee !== 'owner') { ui.agentKey = sessionGroupKey(t); ui.agentRepId = num; }
      }
      if (markedVisitTaskId === num) markedVisitTaskId = 0;
      setHash(buildHash());
      markVisitReadIfNeeded(num);
      loadTask(num);
      render(true);
      return;
    }
    openTaskOverlay(num);
  };

  const openSubagent = (idOrIdx, agentKey = ui.agentKey, repId = ui.agentRepId) => {
    const a = findAgent(agentKey, repId) || (activeTaskId() ? findAgent('', activeTaskId()) : null);
    const k = a?.key || agentKey, rid = Number(a?.rep?.id || repId || activeTaskId() || 0);
    if (!k) { rightPanel.setOpen(true, 'subagents'); return; }
    const subs = getMergedSubs(a);
    const s = typeof idOrIdx === 'number' ? subs[idOrIdx] : subs.find(x => String(x.id) === String(idOrIdx) || String(x.name || '').toLowerCase() === String(idOrIdx || '').toLowerCase());
    const sid = s?.id || (typeof idOrIdx === 'string' ? idOrIdx : '');
    ui.openSubId = sid;
    rightPanel.setOpen(true, 'subagents');
    if (ui.overlayTaskId) closeTaskOverlay();
    if (sid) loadSubTranscript(k, rid, sid, s);
    setHash(buildHash());
    render(true);
  };

  const followUpTask = id => {
    const t = deps.byId?.().get(+id);
    if (!t) return;
    const k = sessionGroupKey(t), list = sessFollowUps.get(k) || [];
    const exists = list.some(x => x.id === +t.id);
    if (exists) sessFollowUps.set(k, list.filter(x => x.id !== +t.id));
    else { list.push({ id: +t.id, title: cleanLabel(t.title || `Task #${t.id}`) }); sessFollowUps.set(k, list); }
    if (ui.overlayTaskId && +ui.overlayTaskId === +t.id) render(true, { overlayOnly: true });
    else if (ui.route === 'task' && +ui.taskId === +t.id) render(true);
    else openAgent(k, t.id, 'tasks');
    if (!exists) setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
  };

  const quoteText = snippet => {
    const clean = String(snippet || '').trim();
    if (!clean || (ui.route !== 'task' && ui.route !== 'agent' && !ui.overlayTaskId)) return false;
    const a = findAgent(); if (!a) return false;
    const list = sessQuotes.get(a.key) || [];
    list.push(clean);
    sessQuotes.set(a.key, list);
    render(true, ui.overlayTaskId ? { overlayOnly: true } : {});
    setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
    return true;
  };

  const isImageFile = file => {
    const t = String(file?.type || '').toLowerCase(), nm = String(file?.name || '').toLowerCase();
    return t.startsWith('image/') || /\.(png|jpe?g|webp|gif|heic|heif|svg|bmp|tiff?)$/.test(nm);
  };
  const addSessionFiles = (key, fileList) => {
    if (!key || !fileList?.length) return;
    const arr = sessFiles.get(key) || [];
    for (const file of fileList) {
      if (file.size > MAX_ATTACHMENT) { ui.toast = { title: 'File too large', detail: `${file.name}: attachments must be 25 MB or smaller.` }; continue; }
      const isImage = isImageFile(file);
      const preview = isImage && typeof URL?.createObjectURL === 'function' && (typeof Blob === 'undefined' || file instanceof Blob) ? URL.createObjectURL(file) : null;
      arr.push({ file, name: file.name || (isImage ? 'photo.jpg' : 'Attachment'), isImage, preview, path: '' });
    }
    sessFiles.set(key, arr);
    render(true, ui.overlayTaskId && !key.startsWith('__') ? { overlayOnly: true } : {});
  };

  const uploadSessionFiles = async batch => {
    const lines = [];
    const nodeParam = typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? '&node=mobile' : '';
    for (const item of batch) {
      if (!item.path) {
        const url = `/api/files?name=${encodeURIComponent(item.name)}${nodeParam}`;
        let res = null;
        // Prefer raw binary upload on mobile/browsers to avoid +33% base64 JSON memory overhead on iPhone photos.
        if (typeof fetch === 'function' && typeof Blob !== 'undefined' && item.file instanceof Blob) {
          const r = await fetch(url, { method: 'POST', headers: { 'content-type': item.file.type || 'application/octet-stream' }, body: item.file });
          const j = await r.json().catch(() => ({}));
          if (!r.ok) throw new Error(j.error || `Could not upload ${item.name} (${r.status})`);
          res = j;
        } else {
          const data = await new Promise((resolve, reject) => {
            const r = new FileReader();
            r.onload = () => resolve(String(r.result || '').split(',')[1] || '');
            r.onerror = () => reject(new Error(`Could not read ${item.name}`));
            r.readAsDataURL(item.file);
          });
          res = await deps.api(url, { data });
        }
        if (!res?.path) throw new Error(`Could not upload ${item.name}`);
        item.path = res.path;
      }
      lines.push(`Attachment: ${item.path}`);
    }
    return lines.join('\n');
  };

  const doTransfer = async (id, target) => {
    const numId = +id || 0;
    if (target !== 'hive' || !numId || ui.transferringTaskId) return;
    ui.transferringTaskId = numId; ui.transferStatusText = 'Transferring to Cloud…';
    render(true);
    const stepTimer = setTimeout(() => { if (ui.transferringTaskId === numId) { ui.transferStatusText = 'Syncing session & moving to Cloud…'; render(true); } }, 1500);
    try {
      const t = deps.byId?.().get(numId);
      const r = await deps.api(`/api/sessions/${numId}/transfer`, { target: 'hive', task_id: numId, agent_id: Number(t?.agent_id || 0) });
      clearTimeout(stepTimer); ui.transferStatusText = 'Finalizing Cloud runtime…';
      const st = deps.getState?.(), aid = Number(r?.agent_id || t?.agent_id || 0), tKey = t ? sessionGroupKey(t) : '';
      for (const item of st?.tasks || []) {
        if (!item || (+item.id !== numId && !(aid > 0 && +item.agent_id === aid) && !(tKey && sessionGroupKey(item) === tKey))) continue;
        item.agent_role = 'worker'; item.session_is_external = false; item.execution_target = 'vm';
        if (item.mode === 'external') item.mode = +item.id === numId ? 'direct' : 'checklist';
        item.device = 'Cloud VM'; item.nodes = ['vm'];
        if (aid > 0) item.agent_id = aid;
        if (r?.name) item.agent_name = r.name;
      }
      if (aid > 0) { ui.agentKey = `a:${aid}`; ui.agentRepId = Number(r?.task_id || numId); }
      render(true);
      ui.toast = { title: 'Transferred to Cloud', detail: r?.message || r?.summary || 'Session is now running in Cloud.', taskId: Number(r?.task_id || r?.session_id || 0) };
      await deps.tick?.();
    } catch (e) { clearTimeout(stepTimer); ui.toast = { title: 'Transfer unavailable', detail: e.message || 'Could not transfer session.' }; }
    finally { ui.transferringTaskId = 0; ui.transferStatusText = ''; render(true); }
  };

  const doMarkAllRead = async (rawProj = '', rawAgentId = 0) => {
    const st = deps.getState?.() || {}, regProjs = st.projects || [], nowTs = Number(st.now || 0) || Date.now();
    const canonProj = canonicalProjectSlug(rawProj, regProjs), aid = Number(rawAgentId || 0), activeA = findAgent();
    const matchSet = new Set(activeA ? activeA.tasks.map(x => +x.id) : []), matchedIds = [];
    for (const t of st.tasks || []) {
      if (!t || t.status !== 'done' || t.assignee === 'owner' || !isPanelTaskUnread(t)) continue;
      const inScope = isNamedProject(canonProj) ? canonicalProjectSlug(t.project, regProjs) === canonProj : (aid > 0 ? Number(t.agent_id) === aid : (matchSet.size ? matchSet.has(+t.id) : true));
      if (!inScope) continue;
      const rv = Math.max(Number(t.updated || 1), nowTs);
      t.reviewed_at = rv; t.checked_at = Math.max(Number(t.checked_at || 0), rv); t.unread_updates = 0;
      matchedIds.push(+t.id);
    }
    if (isNamedProject(canonProj)) { const pm = regProjs.find(p => String(p?.slug || '').toLowerCase() === canonProj.toLowerCase()); if (pm && pm.unread_done_count !== undefined) pm.unread_done_count = 0; }
    if (matchedIds.length) deps.onMarkAllReadLocal?.(matchedIds);
    render(true);
    const payload = { ...(canonProj ? { project: canonProj } : {}), ...(aid > 0 ? { agent_id: aid } : {}) };
    try { await deps.api('/api/tasks/mark-all-read', payload, 'POST', { idempotent: true }); await deps.tick?.(); }
    catch (err) { ui.toast = { title: 'Could not mark all read', detail: err?.message || 'Request failed' }; await deps.tick?.(); }
    render(true);
  };

  function bindRoot() {
    const setAttachFrom = e => {
      const lbl = e.target?.closest?.('[data-v5-attach]');
      if (lbl) { activeAttachTarget = lbl.dataset.v5Attach || 'session'; ensureFilePicker(); }
    };
    root.addEventListener('pointerdown', setAttachFrom, { passive: true });
    root.addEventListener('keydown', e => {
      if (e.key !== 'Enter' && e.key !== ' ') return;
      const lbl = e.target?.closest?.('[data-v5-attach]');
      if (lbl) { e.preventDefault(); activeAttachTarget = lbl.dataset.v5Attach || 'session'; ensureFilePicker()?.click(); }
    });
    root.addEventListener('scroll', e => {
      if (!isLogsView()) return;
      const el = e.target;
      if (!el || (!el.classList?.contains('v5-agent-scroll') && el.id !== 'v5-main')) return;
      if (el.scrollHeight <= el.clientHeight + 24) return;
      const near = (el.scrollHeight - el.scrollTop - el.clientHeight) < 80;
      logsPinnedBottom = near;
      if (!near) pendingLogsBottomKey = '';
    }, { capture: true, passive: true });
    root.addEventListener('contextmenu', e => {
      const btn = e.target?.closest?.('#v5-rail .v5-rbtn[data-v5-proj], #v5-rail .v5-rbtn[data-v5-session]');
      if (!btn) return;
      e.preventDefault();
      const st = deps.getState?.() || {};
      const vw = globalThis.innerWidth || 1280, vh = globalThis.innerHeight || 800;
      const x = Math.min(Math.max(8, e.clientX || 16), Math.max(8, vw - 248));
      const y = Math.min(Math.max(8, e.clientY || 16), Math.max(8, vh - 310));
      if (btn.dataset.v5Proj !== undefined) {
        const sl = btn.dataset.v5Proj, lead = deriveProjectLead(sl, st);
        const rep = lead.leadAgent?.rep || deriveProjects(st).find(p => p.slug === sl)?.rep || null;
        const rootT = lead.leadAgent?.rootTask || rep;
        ui.ctxMenu = { x, y, kind: 'project', slug: sl, taskId: Number(rep?.id || 0), rootTaskId: Number(rootT?.id || rep?.id || 0), title: lead.label || prettySlug(sl), status: rep?.status || '', pinned: Boolean(rep?.pinned), hasFolder: true };
      } else {
        const sk = btn.dataset.v5Session, tid = Number(btn.dataset.v5SessionTask || 0);
        const s = deriveStandaloneSessions(st).find(a => a.key === sk) || findAgent(sk, tid);
        const rep = s?.rep || deps.byId?.().get(tid) || null;
        const rootT = s?.rootTask || rep;
        ui.ctxMenu = { x, y, kind: 'session', slug: s?.projectSlug || '', taskId: Number(rep?.id || tid || 0), rootTaskId: Number(rootT?.id || rep?.id || tid || 0), title: s?.title || cleanLabel(rep?.session_title || rep?.title || 'Session'), status: rep?.status || '', pinned: Boolean(rep?.pinned), hasFolder: false };
      }
      render(true);
    });
    root.addEventListener('click', async e => {
      if (await rightPanel.handleClick(e)) return;
      const curTid = activeTaskId();
      const opt = e.target.closest('#inline-decision [data-option]'); if (opt && curTid) { e.stopPropagation(); return globalThis.answerClarify?.(curTid, +opt.dataset.option); }
      const subCard = e.target.closest('.sub-live-card');
      if (subCard && curTid) {
        e.stopPropagation();
        const nm = subCard.querySelector('strong')?.textContent?.trim() || '';
        const t = deps.byId?.().get(curTid);
        if (t) {
          const k = sessionGroupKey(t), a = findAgent(k, t.id), subs = getMergedSubs(a);
          const hit = subs.find(s => String(s.name || '').trim().toLowerCase() === nm.toLowerCase()) || subs.find(isSubWorking) || subs[0];
          return openSubagent(hit ? hit.id : nm, k, t.id);
        }
      }
      const b = e.target.closest('[data-v5-ctx-close],[data-v5-ctx-act],[data-v5-railtab],[data-v5-session],[data-v5-el-rm],[data-v5-close-task-overlay],[data-v5-route],[data-v5-alwayson],[data-v5-run-consolidation],[data-v5-toggle-index-life],[data-v5-run-index-sync],[data-v5-orch-refresh],[data-v5-proj],[data-v5-view],[data-v5-agent],[data-v5-agent-task],[data-v5-task],[data-v5-apr],[data-v5-pfilt],[data-v5-atab-sess],[data-v5-atfilt],[data-v5-mark-all-read],[data-v5-more-tasks],[data-v5-sub-id],[data-v5-sub-back],[data-v5-sub-refresh],[data-v5-attach],[data-v5-att-preview],[data-v5-att-rm],[data-v5-fu-rm],[data-v5-q-rm],[data-v5-task-resume],[data-v5-atab],[data-v5-vlens],[data-v5-exp],[data-v5-install],[data-v5-transfer],[data-v5-owner-done],[data-v5-owner-edit],[data-v5-owner-edit-cancel],[data-v5-add-proj-owner],[data-v5-drawer],[data-v5-cmd],[data-v5-settings],[data-v5-close-modal],[data-v5-quiet],[data-v5-more-act],[data-v5-more-day],[data-v5-add-day],[data-v5-add-obj],[data-v5-toast-close],[data-v5-copy-toast]'); if (!b) { if (ui.ctxMenu) { ui.ctxMenu = null; render(true); } return; }
      const d = b.dataset;
      if (d.v5CtxClose) { ui.ctxMenu = null; return render(true); }
      if (d.v5CtxAct) {
        const ctx = ui.ctxMenu; ui.ctxMenu = null; render(true);
        if (!ctx || !ctx.taskId) return;
        try {
          if (d.v5CtxAct === 'pause') await deps.pauseTask?.(ctx.taskId);
          else if (d.v5CtxAct === 'resume') await deps.resumeTask?.(ctx.taskId);
          else if (d.v5CtxAct === 'pin') {
            if (deps.togglePin) await deps.togglePin(ctx.taskId, !ctx.pinned);
            else { await deps.api(`/api/tasks/${ctx.taskId}/pin`, { pinned: !ctx.pinned }); await deps.tick?.(); }
          }
          else if (d.v5CtxAct === 'rename') await deps.renameSession?.(ctx.rootTaskId || ctx.taskId, ctx.title || '');
          else if (d.v5CtxAct === 'assign-folder') {
            const folder = globalThis.prompt?.('Assign folder path to promote into a Project:', '');
            if (folder && folder.trim()) {
              const r = await deps.api(`/api/tasks/${ctx.taskId}/assign-folder`, { folder: folder.trim() });
              ui.railTab = 'projects';
              await deps.tick?.();
              if (r?.project || r?.slug) return openProject(r.project || r.slug);
            }
          }
          else if (d.v5CtxAct === 'handoff-mac' || d.v5CtxAct === 'handoff-vm') {
            const target = d.v5CtxAct === 'handoff-mac' ? 'mac' : 'vm';
            const r = await deps.api(`/api/tasks/${ctx.taskId}/handoff-node`, { target });
            ui.toast = { title: target === 'mac' ? 'Switched to Local Mac' : 'Handed off to Cloud VM', detail: r?.note || 'Updated execution node.' };
            await deps.tick?.();
          }
          else if (d.v5CtxAct === 'retire') await deps.retireTask?.(ctx.taskId);
        } catch (err) { ui.toast = { title: 'Action failed', detail: err?.message || 'Request failed' }; }
        return render(true);
      }
      if (ui.ctxMenu) ui.ctxMenu = null;
      if (d.v5Railtab) { ui.railTab = d.v5Railtab === 'sessions' ? 'sessions' : 'projects'; ui.showQuiet = false; return render(true); }
      if (d.v5Session) return openAgent(d.v5Session, +d.v5SessionTask || 0);
      if (d.v5ElRm !== undefined) {
        const a = findAgent();
        if (a) { const arr = [...(sessElements.get(a.key) || [])]; arr.splice(+d.v5ElRm, 1); sessElements.set(a.key, arr); }
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
        return render(true);
      }
      if (d.v5CloseTaskOverlay) { if (d.v5CloseTaskOverlay === 'backdrop' && e.target !== b) return; e.preventDefault(); e.stopPropagation(); return closeTaskOverlay(); }
      if (d.v5Install) { e.stopPropagation(); b.disabled = true; b.textContent = 'Installing…'; try { await deps.api('/api/addons/install', { slug: d.v5Install }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Install failed', detail: err.message }; } return render(true); }
      if (d.v5Route) { leaveCurrentTask(); ui.route = d.v5Route; ui.taskLimit = 60; ui.drawerOpen = false; ui.editingOwnerId = 0; setHash(buildHash()); if (ui.route === 'addons') loadMarket(); }
      else if (d.v5Alwayson) { leaveCurrentTask(); ui.route = 'alwayson_agent'; ui.alwaysOnId = d.v5Alwayson; ui.drawerOpen = false; setHash(buildHash()); if (ui.alwaysOnId === 'orchestrator') loadOrchestratorLogs(); }
      else if (d.v5OrchRefresh) { loadOrchestratorLogs(); return; }
      else if (d.v5RunConsolidation) { b.disabled = true; b.textContent = 'Running…'; try { await deps.api('/api/knowledge/consolidate', {}); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Consolidation failed', detail: err.message }; } return render(true); }
      else if (d.v5ToggleIndexLife !== undefined) { try { await deps.api('/api/index-life/config', { enabled: d.v5ToggleIndexLife === '1' }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Update failed', detail: err.message }; } return render(true); }
      else if (d.v5RunIndexSync) { b.disabled = true; b.textContent = 'Starting…'; try { await deps.api('/api/sessions', { title: 'Index My Life', node: 'dashboard', personal_audit: { mode: 'sync', continuous: true } }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Sync failed', detail: err.message }; } return render(true); }
      else if (d.v5Proj !== undefined) return openProject(d.v5Proj);
      else if (d.v5View) { leaveCurrentTask(); ui.route = 'view'; ui.viewId = d.v5View; ui.viewQuery = ''; ui.expKey = ''; ui.drawerOpen = false; setHash(buildHash()); }
      else if (d.v5Agent) return openAgent(d.v5Agent, +d.v5AgentTask || 0);
      else if (d.v5AgentTask) return openAgentForTask(+d.v5AgentTask);
      else if (d.v5Task) return openTask(d.v5Task);
      else if (d.v5Apr) ui.openAprId = ui.openAprId === d.v5Apr ? '' : d.v5Apr;
      else if (d.v5Pfilt) { ui.projFilter = d.v5Pfilt; ui.taskLimit = 60; }
      else if (d.v5AtabSess) {
        ui.agentTab = d.v5AtabSess === 'logs' ? 'logs' : 'tasks';
        const a = findAgent(); if (a) { setHash(buildHash()); if (ui.agentTab === 'logs') loadSessionData(a.key, a.rep.id, true); }
      }
      else if (d.v5Atfilt) { ui.agentTaskFilter = d.v5Atfilt; ui.taskLimit = 60; }
      else if (d.v5MarkAllRead) return doMarkAllRead(d.v5MarProj || '', +d.v5MarAgent || 0);
      else if (d.v5MoreTasks) ui.taskLimit = (Number(ui.taskLimit) || 60) + 60;
      else if (d.v5SubId) { return openSubagent(d.v5SubId); }
      else if (d.v5SubBack) { ui.openSubId = ''; setHash(buildHash()); }
      else if (d.v5SubRefresh) {
        const a = findAgent();
        if (a && ui.openSubId) {
          const s = getMergedSubs(a).find(x => String(x.id) === String(ui.openSubId));
          return loadSubTranscript(a.key, a.rep.id, ui.openSubId, s);
        }
      }
      else if (d.v5TaskResume) { await deps.resumeTask?.(+d.v5TaskResume); return render(true, ui.overlayTaskId ? { overlayOnly: true } : {}); }
      else if (d.v5Attach) { activeAttachTarget = d.v5Attach || 'session'; ensureFilePicker(); return; }
      else if (d.v5AttPreview !== undefined) {
        const k = attachKeyFor(d.v5AttTarget || 'session'), item = k ? (sessFiles.get(k) || [])[+d.v5AttPreview] : null;
        if (item?.preview) deps.openLightbox?.(item.preview, item.name || 'Image');
        return;
      }
      else if (d.v5AttRm !== undefined) {
        const tgt = d.v5AttTarget || 'session', k = attachKeyFor(tgt);
        if (k) {
          const arr = sessFiles.get(k) || [], idx = +d.v5AttRm, rem = arr[idx];
          if (rem?.preview) URL.revokeObjectURL?.(rem.preview);
          arr.splice(idx, 1); sessFiles.set(k, arr);
        }
        if (ui.overlayTaskId && tgt === 'session') return render(true, { overlayOnly: true });
      }
      else if (d.v5FuRm !== undefined) {
        const a = findAgent();
        if (a) sessFollowUps.set(a.key, (sessFollowUps.get(a.key) || []).filter(x => x.id !== +d.v5FuRm));
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
      }
      else if (d.v5QRm !== undefined) {
        const a = findAgent();
        if (a) { const arr = [...(sessQuotes.get(a.key) || [])]; arr.splice(+d.v5QRm, 1); sessQuotes.set(a.key, arr); }
        if (ui.overlayTaskId) return render(true, { overlayOnly: true });
      }
      else if (d.v5Atab) { ui.addonsTab = d.v5Atab; if (ui.addonsTab === 'marketplace') loadMarket(); }
      else if (d.v5Vlens) ui.viewLens = d.v5Vlens;
      else if (d.v5Exp) { if (e.target.closest('a')) return; ui.expKey = ui.expKey === d.v5Exp ? '' : d.v5Exp; }
      else if (d.v5Transfer) return doTransfer(d.v5Transfer, d.v5Target);
      else if (d.v5OwnerDone) {
        e.stopPropagation();
        const oid = +d.v5OwnerDone;
        try {
          await deps.api(`/api/tasks/${oid}/complete`, {});
          if (ui.overlayTaskId === oid) closeTaskOverlay();
          await deps.tick?.();
        } catch (err) { ui.toast = { title: 'Could not complete', detail: err.message }; }
      }
      else if (d.v5OwnerEdit) { e.stopPropagation(); ui.editingOwnerId = +d.v5OwnerEdit; render(true); return root.querySelector('#v5-edit-owner-inp')?.focus(); }
      else if (d.v5OwnerEditCancel) { e.stopPropagation(); ui.editingOwnerId = 0; }
      else if (d.v5AddProjOwner) { ui.addingProjOwner = !ui.addingProjOwner; render(true); return root.querySelector('#v5-add-proj-owner-inp')?.focus(); }
      else if (d.v5Drawer !== undefined) ui.drawerOpen = d.v5Drawer === '1' ? !ui.drawerOpen : false;
      else if (d.v5Cmd) return deps.openSearch?.();
      else if (d.v5Settings) { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); }
      else if (d.v5CloseModal) { if (d.v5CloseModal === 'backdrop' && e.target !== b) return; ui.settingsOpen = false; }
      else if (d.v5Quiet) ui.showQuiet = !ui.showQuiet;
      else if (d.v5MoreAct) ui.homeAllAct = !ui.homeAllAct;
      else if (d.v5MoreDay) ui.homeAllDay = !ui.homeAllDay;
      else if (d.v5AddDay) { ui.addingDay = !ui.addingDay; render(true); return root.querySelector('#v5-add-day-inp')?.focus(); }
      else if (d.v5AddObj) { ui.addingObj = !ui.addingObj; render(true); return root.querySelector('#v5-add-obj-inp')?.focus(); }
      else if (d.v5ToastClose) ui.toast = null;
      else if (d.v5CopyToast) { navigator.clipboard?.writeText(ui.toast?.cmd || '').then(() => { b.textContent = 'Copied'; setTimeout(() => { if (b.isConnected) b.textContent = 'Copy command'; }, 1400); }); return; }
      render(true);
    });
    const currentDropKey = () => {
      if (ui.overlayTaskId || ui.route === 'task') return findAgent()?.key || '';
      if (ui.route === 'agent') return findAgent()?.key || (ui.projectSlug ? `__lead__:${ui.projectSlug}` : '');
      if (ui.route === 'home') return '__home__';
      return '';
    };
    root.addEventListener('paste', e => {
      const k = currentDropKey(); if (!k) return;
      const cd = e.clipboardData;
      const files = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
      if (files.length) { e.preventDefault(); addSessionFiles(k, files); }
    });
    root.addEventListener('dragover', e => { if (currentDropKey() && Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
    root.addEventListener('drop', e => {
      const k = currentDropKey();
      if (!k || !e.dataTransfer?.files?.length) return;
      e.preventDefault(); addSessionFiles(k, [...e.dataTransfer.files]);
    });
    root.addEventListener('input', e => {
      if (rightPanel.handleInput(e)) return;
      if (e.target.id === 'v5-proj-q') { ui.projQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-view-q') { ui.viewQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-new-session-prompt') { newSessionDraft = e.target.value; }
      else if (e.target.id === 'v5-new-session-folder') { newSessionFolder = e.target.value; render(true); }
      else if (e.target.id === 'v5-session-inp') { const a = findAgent(); if (a) sessDrafts.set(a.key, e.target.value); }
      else if (e.target.id === 'v5-compose-inp') { sessDrafts.set('__home__', e.target.value); }
      else if (e.target.id === 'v5-lead-start-inp') { sessDrafts.set(`__lead__:${ui.projectSlug || ''}`, e.target.value); }
    });
    root.addEventListener('submit', async e => {
      if (rightPanel.handleSubmit(e)) return;
      e.preventDefault(); const fid = e.target.id, inp = e.target.querySelector('input[type=text],input:not([type=file]),textarea'), val = inp?.value.trim() || '';
      try {
        if (fid === 'v5-new-session-form') {
          const promptVal = (e.target.querySelector('#v5-new-session-prompt')?.value ?? newSessionDraft).trim();
          const folderVal = (e.target.querySelector('#v5-new-session-folder')?.value ?? newSessionFolder).trim().replace(/[\\/]+$/, '');
          if (!promptVal && !folderVal) return;
          const node = typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? 'mobile' : 'dashboard';
          newSessionDraft = ''; newSessionFolder = '';
          if (folderVal) {
            const base = folderVal.split(/[\\/]/).filter(Boolean).pop() || 'project';
            const slug = base.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '') || 'project';
            await deps.api('/api/projects', { slug, title: prettySlug(slug), path: folderVal });
            const s = await deps.api('/api/sessions', { prompt: promptVal || `Initialize ${prettySlug(slug)}`, project: slug, folder: folderVal, node });
            ui.railTab = 'projects';
            await deps.tick?.();
            return openProject(slug || s?.project || '');
          }
          const s = await deps.api('/api/sessions', { prompt: promptVal, node });
          ui.railTab = 'sessions';
          await deps.tick?.();
          if (s?.id) return openAgentForTask(s.id);
        }
        else if (fid === 'v5-home-composer') {
          const batch = [...(sessFiles.get('__home__') || [])];
          if (!val && !batch.length) return;
          if (inp) inp.value = '';
          sessDrafts.set('__home__', ''); sessFiles.set('__home__', []); render(true);
          try {
            const attText = batch.length ? await uploadSessionFiles(batch) : '';
            const body = [val, attText].filter(Boolean).join('\n\n');
            const s = await deps.api('/api/sessions', { prompt: body, node: typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? 'mobile' : 'dashboard' });
            for (const item of batch) if (item.preview) URL.revokeObjectURL?.(item.preview);
            await deps.tick?.();
            if (s?.id) return openAgentForTask(s.id);
          } catch (err) { sessDrafts.set('__home__', val); sessFiles.set('__home__', batch); ui.toast = { title: 'Could not upload photo', detail: err.message }; }
        }
        else if (fid === 'v5-lead-start-composer') {
          const lk = `__lead__:${ui.projectSlug || ''}`, batch = [...(sessFiles.get(lk) || [])];
          if ((!val && !batch.length) || !ui.projectSlug) return;
          if (inp) inp.value = '';
          sessDrafts.set(lk, ''); sessFiles.set(lk, []); render(true);
          try {
            const attText = batch.length ? await uploadSessionFiles(batch) : '';
            const body = [val, attText].filter(Boolean).join('\n\n');
            const s = await deps.api('/api/sessions', { prompt: body, project: ui.projectSlug, node: typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? 'mobile' : 'dashboard' });
            for (const item of batch) if (item.preview) URL.revokeObjectURL?.(item.preview);
            await deps.tick?.();
            if (s?.id) return openProject(ui.projectSlug);
          } catch (err) { sessDrafts.set(lk, val); sessFiles.set(lk, batch); ui.toast = { title: 'Could not upload photo', detail: err.message }; }
        }
        else if (fid === 'v5-session-composer') {
          const a = findAgent(); if (!a) return;
          const batch = [...(sessFiles.get(a.key) || [])], fus = [...(sessFollowUps.get(a.key) || [])], qs = [...(sessQuotes.get(a.key) || [])], els = [...(sessElements.get(a.key) || [])];
          if (!val && !batch.length && !qs.length && !els.length) return;
          if (inp) inp.value = '';
          sessDrafts.set(a.key, '');
          sessFiles.set(a.key, []);
          sessFollowUps.set(a.key, []);
          sessQuotes.set(a.key, []);
          sessElements.set(a.key, []);
          render(true, ui.overlayTaskId ? { overlayOnly: true } : {});
          try {
            const attText = batch.length ? await uploadSessionFiles(batch) : '';
            const curTid = activeTaskId();
            const curTaskObj = curTid ? deps.byId?.().get(curTid) : null;
            const effFus = [...fus];
            if (curTaskObj && curTaskObj.assignee !== 'owner' && !effFus.some(x => +x.id === +curTaskObj.id)) {
              effFus.unshift({ id: +curTaskObj.id, title: cleanLabel(curTaskObj.title || curTaskObj.session_title || `Task #${curTaskObj.id}`) });
            }
            const fuPrefix = !val.includes('Follow up on ') ? effFus.map(x => `> Follow up on “${x.title}”`).join('\n') : '';
            const qPrefix = qs.map(q => String(q).split('\n').map(l => l ? `> ${l}` : '>').join('\n')).join('\n\n');
            const elPrefix = els.map(formatPickedElementPrompt).join('\n');
            const body = [fuPrefix, qPrefix, elPrefix, val, attText].filter(Boolean).join('\n\n');
            const targetId = curTid || a.rep.id;
            const payload = { text: body, ...(effFus[0]?.id ? { follows_up_task_id: effFus[0].id } : {}) };
            await deps.api(`/api/tasks/${targetId}/message`, payload);
            for (const item of batch) if (item.preview) URL.revokeObjectURL?.(item.preview);
            if (isLogsView()) { logsPinnedBottom = true; pendingLogsBottomKey = lastShellKey || `agent:${a.key}:${ui.projectSlug}:${ui.agentTab}`; }
            await deps.tick?.();
            loadSessionData(a.key, a.rep.id, true);
          } catch (err) {
            sessDrafts.set(a.key, val);
            sessFiles.set(a.key, batch);
            sessFollowUps.set(a.key, fus);
            sessQuotes.set(a.key, qs);
            sessElements.set(a.key, els);
            ui.toast = { title: 'Could not send message', detail: err.message };
          }
        }
        else if (fid === 'v5-decision-reply' && activeTaskId()) {
          if (!val) return;
          inp.value = '';
          await deps.api(`/api/tasks/${activeTaskId()}/clarify`, { choice: val, answer: val, note: val });
          await deps.tick?.();
        }
        else if (fid === 'v5-add-day-form') { if (!val) return; inp.value = ''; ui.addingDay = false; await deps.api('/api/tasks', { title: val, assignee: 'owner', estimated_mins: 30 }); await deps.tick?.(); }
        else if (fid === 'v5-add-proj-owner-form') { if (!val) return; inp.value = ''; ui.addingProjOwner = false; await deps.api('/api/tasks', { title: val, assignee: 'owner', project: ui.projectSlug || '', estimated_mins: 30 }); await deps.tick?.(); }
        else if (fid === 'v5-edit-owner-form') { const oid = +e.target.dataset.v5EditOwnerId || ui.editingOwnerId; if (!val || !oid) return; ui.editingOwnerId = 0; await deps.api(`/api/tasks/${oid}/config`, { title: val, resume: false }); await deps.tick?.(); }
        else if (fid === 'v5-add-obj-form') { if (!val) return; inp.value = ''; ui.addingObj = false; const v = deriveViews(deps.getState()).find(x => x.id === ui.viewId); await deps.api('/api/objects', { kind: v?.kinds?.[0] || 'note', title: val, data: { text: val } }); await deps.tick?.(); }
      } catch (err) { ui.toast = { title: 'Action failed', detail: err.message }; }
      render(true);
    });
  }

  function render(force = false, opts = {}) {
    applyBody(); if (!root || typeof document === 'undefined') return;
    if (ui.route === 'agent' && !ui.agentKey) { const a0 = findAgent(); if (a0) ui.agentKey = a0.key; }
    const ae = document.activeElement, fid = root.contains(ae) && ['INPUT', 'TEXTAREA'].includes(ae?.tagName) ? ae.id : '';
    const rpProps = rightPanel.getRenderProps();
    const shellKey = ui.route === 'task' ? `task:${ui.taskId}` : ui.route === 'agent' ? `agent:${ui.agentKey}:${ui.projectSlug}:${ui.agentTab}` : `${ui.route}:${ui.projectSlug}:${ui.viewId}`;
    const overlayKey = `${ui.overlayTaskId}`;
    const sameShell = shellKey === lastShellKey && Boolean(root.querySelector('.v5-shell'));
    const sameOverlay = overlayKey === lastOverlayKey;
    const keepComposerLive = !force && sameShell && fid === 'v5-session-inp' && Boolean(root.querySelector('.v5-composer-dock'));
    if (!force && !keepComposerLive && ((fid && (fid.startsWith('sr-inp-') || fid === 'v5-compose-inp' || fid === 'v5-session-inp' || fid === 'v5-decision-inp' || fid === 'v5-edit-owner-inp' || fid === 'v5-add-proj-owner-inp' || fid === 'v5-lead-start-inp' || fid === 'v5-new-session-prompt' || fid === 'v5-new-session-folder' || fid === 'v5-browser-url' || fid === 'v5-files-q')) || ui.ctxMenu)) return;
    const ss = fid ? ae.selectionStart : 0, se = fid ? ae.selectionEnd : 0;
    const logsMode = isLogsView();
    const bgScrollEl = (logsMode ? scrollElForLogs() : null) || root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    const bgTop = bgScrollEl?.scrollTop || 0;
    if (!sameShell) {
      if (logsMode) { pendingLogsBottomKey = shellKey; logsPinnedBottom = true; }
      else { pendingLogsBottomKey = ''; }
    } else if (logsMode && bgScrollEl && bgScrollEl.scrollHeight > bgScrollEl.clientHeight + 24 && pendingLogsBottomKey !== shellKey) {
      logsPinnedBottom = (bgScrollEl.scrollHeight - bgScrollEl.scrollTop - bgScrollEl.clientHeight) < 80;
    }
    const ovScrollEl = root.querySelector('.v5-task-ov-body');
    const ovTop = ovScrollEl?.scrollTop || 0;
    const st = deps.getState(), projects = deriveProjects(st), fProjects = deriveFolderProjects(st), sSessions = deriveStandaloneSessions(st), views = deriveViews(st);
    let taskOutcomeHtml = '', taskOutcomeText = '', approvalBannerHtml = '', agentLogsHtml = '', agentSubagents = [], openSubTranscript = null, sessFollowUpsList = [], sessQuotesList = [], sessElList = [], sessAttList = [], sessDraftStr = '', taskErrorRecoveryHtml = '';
    let overlayOutcomeHtml = null, overlayOutcomeText = '', overlayApprovalHtml = '', overlayErrorRecoveryHtml = '', ovFu = null, ovQ = null, ovEl = null, ovAtt = null, ovDraft = null;
    if (ui.route === 'home' && ui.openAprId) { const a = (st.approvals || []).find(x => x.id === ui.openAprId); if (a) approvalBannerHtml = deps.renderApprovals([a]); else ui.openAprId = ''; }
    const activeA = findAgent();
    if (activeA) {
      agentSubagents = sessionSubs.get(activeA.key) || [];
      if (rpProps.open && rpProps.tab === 'subagents' && ui.openSubId) {
        const rec = subTranscripts.get(`${activeA.key}:${ui.openSubId}`);
        if (rec) openSubTranscript = { loading: rec.loading, name: rec.name, html: deps.renderSubagentLogs ? deps.renderSubagentLogs(rec.rows, rec.name, rec.subagent, activeA.rep) : '' };
      }
      sessFollowUpsList = sessFollowUps.get(activeA.key) || [];
      sessQuotesList = sessQuotes.get(activeA.key) || [];
      sessElList = sessElements.get(activeA.key) || [];
      sessAttList = sessFiles.get(activeA.key) || [];
      sessDraftStr = sessDrafts.get(activeA.key) || '';
    }
    if (ui.route === 'agent' && activeA) {
      if (!ui.agentKey) ui.agentKey = activeA.key;
      const tIds = new Set(activeA.tasks.map(x => +x.id)), aIds = new Set(activeA.tasks.map(x => +x.agent_id).filter(n => n > 0));
      const aps = (st.approvals || []).filter(ap => tIds.has(+ap.task_id) || aIds.has(+ap.agent_id));
      approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
      if (ui.agentTab === 'logs') agentLogsHtml = deps.renderSessionLogs ? deps.renderSessionLogs(sessionLogs.get(activeA.key) || [], activeA.rep) : '';
    }
    if (ui.route === 'task' && ui.taskId) {
      const t = (st.tasks || []).find(x => +x.id === +ui.taskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
        const subs = t.assignee !== 'owner' ? (sessionSubs.get(sessionGroupKey(t)) || []) : [];
        taskOutcomeHtml = deps.renderTaskOutcome(t, subs); taskOutcomeText = deps.getTaskOutcomeText ? deps.getTaskOutcomeText(t) : (t.outcome || '');
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) taskErrorRecoveryHtml = deps.renderErrorRecovery(t);
      }
    }
    if (ui.overlayTaskId > 0) {
      const t = (st.tasks || []).find(x => +x.id === +ui.overlayTaskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        overlayApprovalHtml = aps.length ? deps.renderApprovals(aps) : '';
        const subs = t.assignee !== 'owner' ? (sessionSubs.get(sessionGroupKey(t)) || []) : [];
        overlayOutcomeHtml = deps.renderTaskOutcome(t, subs); overlayOutcomeText = deps.getTaskOutcomeText ? deps.getTaskOutcomeText(t) : (t.outcome || '');
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) overlayErrorRecoveryHtml = deps.renderErrorRecovery(t);
        if (activeA) { ovFu = sessFollowUpsList; ovQ = sessQuotesList; ovEl = sessElList; ovAtt = sessAttList; ovDraft = sessDraftStr; }
      } else {
        overlayOutcomeHtml = '';
      }
    }
    const orchestratorLogsHtml = ui.route === 'alwayson_agent' && ui.alwaysOnId === 'orchestrator' ? (deps.renderSessionLogs?.(orchestratorLogs) || '') : '';
    const limitKey = `${ui.route}|${ui.projectSlug}|${ui.agentKey}|${ui.agentTaskFilter || 'all'}|${ui.projFilter || 'active'}`;
    if (limitKey !== lastTaskLimitKey) { lastTaskLimitKey = limitKey; ui.taskLimit = 60; }
    const nextHtml = renderCalmRailShellHtml({
      state: st, ui, projects, folderProjects: fProjects, standaloneSessions: sSessions, views, market,
      rightPanel: rpProps, renderMd: deps.renderMd || null,
      taskOutcomeHtml, settingsBodyHtml: ui.settingsOpen ? deps.renderSettingsBody() : '',
      approvalBannerHtml, agentLogsHtml, agentSubagents, openSubTranscript,
      sessFollowUps: sessFollowUpsList, sessQuotes: sessQuotesList, sessElements: sessElList, sessAttachments: sessAttList, sessDraft: sessDraftStr,
      taskErrorRecoveryHtml, orchestratorLogsHtml,
      overlayOutcomeHtml, overlayApprovalHtml, overlayErrorRecoveryHtml, taskOutcomeText, overlayOutcomeText,
      overlayFollowUps: ovFu, overlayQuotes: ovQ, overlayElements: ovEl, overlayAttachments: ovAtt, overlayDraft: ovDraft,
      homeAttachments: sessFiles.get('__home__') || [], homeDraft: sessDrafts.get('__home__') || '',
      leadAttachments: sessFiles.get(`__lead__:${ui.projectSlug || ''}`) || [], leadDraft: sessDrafts.get(`__lead__:${ui.projectSlug || ''}`) || '',
      newSessionDraft, newSessionFolder, esc: deps.esc,
    });
    if (!opts.overlayOnly && !(force && fid) && lastRenderedShellHtml && nextHtml === lastRenderedShellHtml && Boolean(root.innerHTML)) {
      lastShellKey = shellKey; lastOverlayKey = overlayKey;
      if (logsMode && (pendingLogsBottomKey === shellKey || logsPinnedBottom)) {
        snapLogsToBottom(scrollElForLogs());
        if (pendingLogsBottomKey === shellKey && hasLoadedLogsContent()) pendingLogsBottomKey = '';
      }
      return;
    }
    const patchInner = (cacheKey, curEl, nxtEl, { scrollHost = null, keepDetails = false } = {}) => {
      if (!curEl || !nxtEl) return false;
      const html = nxtEl.innerHTML;
      if (patchCache.get(cacheKey) === html) return false;
      const savedScroll = scrollHost ? scrollHost.scrollTop : 0;
      const openIdx = keepDetails && curEl.querySelectorAll
        ? [...curEl.querySelectorAll('details')].map((el, i) => (el.open ? i : -1)).filter(i => i >= 0)
        : [];
      curEl.innerHTML = html;
      patchCache.set(cacheKey, html);
      if (openIdx.length && curEl.querySelectorAll) {
        const nextDets = curEl.querySelectorAll('details');
        for (const i of openIdx) if (nextDets[i]) nextDets[i].open = true;
      }
      if (scrollHost && savedScroll > 0 && Math.abs(scrollHost.scrollTop - savedScroll) > 1) scrollHost.scrollTop = savedScroll;
      return true;
    };
    const canTemplate = typeof document.createElement === 'function';
    const syncChips = (curDock, nxtDock) => {
      const cf = curDock?.querySelector?.('.v5-sess-comp'), nf = nxtDock?.querySelector?.('.v5-sess-comp'); if (!cf || !nf) return;
      const cc = cf.querySelector('.v5-comp-chips'), nc = nf.querySelector('.v5-comp-chips');
      if (cc && nc) { if (cc.innerHTML !== nc.innerHTML) cc.innerHTML = nc.innerHTML; }
      else if (!cc && nc) cf.insertBefore(nc.cloneNode(true), cf.firstChild);
      else if (cc && !nc) cc.remove();
    };
    const ovSlot = root.querySelector('#v5-overlay-slot');
    const patchOvSlot = tpl => {
      const nxtSlot = tpl.content.querySelector('#v5-overlay-slot');
      if (!nxtSlot) return;
      if (sameOverlay && ui.overlayTaskId > 0 && root.querySelector('.v5-task-ov-body') && tpl.content.querySelector('.v5-task-ov-body')) {
        patchInner('ov-head', root.querySelector('.v5-task-ov-head'), tpl.content.querySelector('.v5-task-ov-head'));
        const curBody = root.querySelector('.v5-task-ov-body'), nxtBody = tpl.content.querySelector('.v5-task-ov-body');
        if (curBody.className !== nxtBody.className) curBody.className = nxtBody.className;
        const curIn = curBody.querySelector('.v5-task-ov-inner'), nxtIn = nxtBody.querySelector('.v5-task-ov-inner');
        if (curIn && nxtIn) patchInner('ov-body', curIn, nxtIn, { scrollHost: curBody, keepDetails: true });
        else if (patchCache.get('ov-body') !== nxtBody.innerHTML) { curBody.innerHTML = nxtBody.innerHTML; patchCache.set('ov-body', nxtBody.innerHTML); }
        const curOvDock = root.querySelector('.v5-task-modal .v5-composer-dock'), nxtOvDock = tpl.content.querySelector('.v5-task-modal .v5-composer-dock');
        if (fid !== 'v5-session-inp') {
          if (curOvDock && nxtOvDock) patchInner('ov-comp', curOvDock, nxtOvDock);
          else if (!curOvDock && nxtOvDock) { root.querySelector('.v5-task-modal')?.appendChild(nxtOvDock.cloneNode(true)); patchCache.set('ov-comp', nxtOvDock.innerHTML); }
          else if (curOvDock && !nxtOvDock) { curOvDock.remove(); patchCache.delete('ov-comp'); }
        } else syncChips(curOvDock, nxtOvDock);
      } else if (opts.overlayOnly || patchCache.get('ov-slot') !== nxtSlot.innerHTML || !sameOverlay) {
        ovSlot.innerHTML = nxtSlot.innerHTML;
        patchCache.set('ov-slot', nxtSlot.innerHTML);
        patchCache.set('ov-head', tpl.content.querySelector('.v5-task-ov-head')?.innerHTML ?? '');
        patchCache.set('ov-body', tpl.content.querySelector('.v5-task-ov-inner')?.innerHTML ?? tpl.content.querySelector('.v5-task-ov-body')?.innerHTML ?? '');
        patchCache.set('ov-comp', tpl.content.querySelector('.v5-task-modal .v5-composer-dock')?.innerHTML ?? '');
      }
    };
    if (sameShell && canTemplate && ovSlot && root.querySelector('.v5-shell')) {
      const tpl = document.createElement('template');
      tpl.innerHTML = nextHtml;
      const curShell = root.querySelector('.v5-shell'), nxtShell = tpl.content.querySelector('.v5-shell');
      if (curShell && nxtShell && curShell.className !== nxtShell.className) curShell.className = nxtShell.className;
      if (opts.overlayOnly) {
        patchOvSlot(tpl);
        const bgDock = root.querySelector('.v5-shell .v5-composer-dock'), nxtBgDock = tpl.content.querySelector('.v5-shell .v5-composer-dock');
        if (bgDock && nxtBgDock) { if (fid !== 'v5-session-inp' && patchCache.get('bg-dock') !== nxtBgDock.outerHTML) { bgDock.outerHTML = nxtBgDock.outerHTML; patchCache.set('bg-dock', nxtBgDock.outerHTML); } else if (fid === 'v5-session-inp') syncChips(bgDock, nxtBgDock); }
        for (const row of root.querySelectorAll('.v5-shell [data-v5-task]')) {
          const nxtRow = tpl.content.querySelector(`.v5-shell [data-v5-task="${row.dataset.v5Task}"]`);
          if (nxtRow && row.className !== nxtRow.className) row.className = nxtRow.className;
          const dCur = row.querySelector('.v5-dot'), dNxt = nxtRow?.querySelector('.v5-dot');
          if (dCur && dNxt && dCur.className !== dNxt.className) dCur.className = dNxt.className;
        }
        lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
        return;
      }
      const railEl = root.querySelector('#v5-rail');
      patchInner('rail', railEl, tpl.content.querySelector('#v5-rail'), { scrollHost: railEl });
      patchInner('sub-bar', root.querySelector('.v5-sub-bar'), tpl.content.querySelector('.v5-sub-bar'));
      const curAgentScroll = root.querySelector('.v5-agent-scroll'), nxtAgentScroll = tpl.content.querySelector('.v5-agent-scroll');
      if (curAgentScroll && nxtAgentScroll) {
        const curCanvas = curAgentScroll.querySelector('.v5-canvas'), nxtCanvas = nxtAgentScroll.querySelector('.v5-canvas');
        if (curCanvas && nxtCanvas) patchInner('bg-canvas', curCanvas, nxtCanvas, { scrollHost: curAgentScroll, keepDetails: true });
        else patchInner('bg-scroll', curAgentScroll, nxtAgentScroll, { scrollHost: curAgentScroll, keepDetails: true });
        const curDock = root.querySelector('.v5-shell .v5-composer-dock'), nxtDock = tpl.content.querySelector('.v5-shell .v5-composer-dock');
        if (curDock && nxtDock) { if (fid !== 'v5-session-inp' && patchCache.get('bg-dock') !== nxtDock.outerHTML) { curDock.outerHTML = nxtDock.outerHTML; patchCache.set('bg-dock', nxtDock.outerHTML); } else if (fid === 'v5-session-inp') syncChips(curDock, nxtDock); }
      } else {
        const curMain = root.querySelector('#v5-main'), nxtMain = tpl.content.querySelector('#v5-main');
        if (curMain && nxtMain) {
          const curCanvas = curMain.querySelector('.v5-canvas, .v5-canvas-wide'), nxtCanvas = nxtMain.querySelector('.v5-canvas, .v5-canvas-wide');
          if (curCanvas && nxtCanvas && curCanvas.className === nxtCanvas.className) patchInner('bg-main-canvas', curCanvas, nxtCanvas, { scrollHost: curMain, keepDetails: true });
          else patchInner('bg-main', curMain, nxtMain, { scrollHost: curMain, keepDetails: true });
        }
      }
      patchOvSlot(tpl);
      // Patch right-side inspector panel in place (preserving #v5-browser-frame when src is unchanged)
      const curRp = root.querySelector('#v5-rpanel'), nxtRp = tpl.content.querySelector('#v5-rpanel');
      const curScrim = root.querySelector('.v5-rp-scrim'), nxtScrim = tpl.content.querySelector('.v5-rp-scrim');
      if (curRp && nxtRp) {
        patchInner('rp-head', curRp.querySelector('.v5-rp-head'), nxtRp.querySelector('.v5-rp-head'));
        const curFrame = curRp.querySelector('#v5-browser-frame'), nxtFrame = nxtRp.querySelector('#v5-browser-frame');
        if (curFrame && nxtFrame && curFrame.getAttribute('src') === nxtFrame.getAttribute('src')) {
          patchInner('rp-br-bar', curRp.querySelector('.v5-br-bar'), nxtRp.querySelector('.v5-br-bar'));
          patchInner('rp-br-links', curRp.querySelector('.v5-br-links'), nxtRp.querySelector('.v5-br-links'));
        } else {
          patchInner('rp-body', curRp.querySelector('.v5-rp-body'), nxtRp.querySelector('.v5-rp-body'), { scrollHost: curRp.querySelector('.v5-rp-scroll'), keepDetails: true });
        }
      } else if (!curRp && nxtRp && curShell) {
        if (nxtScrim) curShell.appendChild(nxtScrim.cloneNode(true));
        curShell.appendChild(nxtRp.cloneNode(true));
        patchCache.set('rp-head', nxtRp.querySelector('.v5-rp-head')?.innerHTML ?? '');
        patchCache.set('rp-body', nxtRp.querySelector('.v5-rp-body')?.innerHTML ?? '');
      } else if (curRp && !nxtRp) {
        curScrim?.remove(); curRp.remove();
        for (const k of ['rp-head', 'rp-body', 'rp-br-bar', 'rp-br-links']) patchCache.delete(k);
      }
      patchInner('ctx-slot', root.querySelector('#v5-ctx-slot'), tpl.content.querySelector('#v5-ctx-slot'));
      const curSet = root.querySelector('.v5-backdrop[data-v5-close-modal="backdrop"]'), nxtSet = tpl.content.querySelector('.v5-backdrop[data-v5-close-modal="backdrop"]');
      if (curSet && nxtSet) patchInner('settings-body', curSet.querySelector('.v5-modal-body'), nxtSet.querySelector('.v5-modal-body'), { scrollHost: curSet.querySelector('.v5-modal-body') });
      else if (!curSet && nxtSet) { root.appendChild(nxtSet.cloneNode(true)); patchCache.set('settings-body', nxtSet.querySelector('.v5-modal-body')?.innerHTML ?? ''); }
      else if (curSet && !nxtSet) { curSet.remove(); patchCache.delete('settings-body'); }
      const curToast = root.querySelector('.v5-toast'), nxtToast = tpl.content.querySelector('.v5-toast');
      if (curToast && nxtToast) patchInner('toast', curToast, nxtToast);
      else if (!curToast && nxtToast) { root.appendChild(nxtToast.cloneNode(true)); patchCache.set('toast', nxtToast.innerHTML); }
      else if (curToast && !nxtToast) { curToast.remove(); patchCache.delete('toast'); }
      lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
      const nextBg = (logsMode ? scrollElForLogs() : null) || root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
      if (logsMode && (pendingLogsBottomKey === shellKey || logsPinnedBottom)) { snapLogsToBottom(nextBg); if (pendingLogsBottomKey === shellKey && hasLoadedLogsContent()) pendingLogsBottomKey = ''; }
      return;
    }
    if (nextHtml !== lastRenderedShellHtml || !root.innerHTML) {
      root.innerHTML = nextHtml;
      patchCache.clear();
    }
    lastShellKey = shellKey; lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
    if (canTemplate) {
      for (const [k, s, outer] of [['rail', '#v5-rail'], ['sub-bar', '.v5-sub-bar'], ['bg-canvas', '.v5-agent-scroll .v5-canvas'], ['bg-scroll', '.v5-agent-scroll'], ['bg-main-canvas', '#v5-main .v5-canvas, #v5-main .v5-canvas-wide'], ['bg-main', '#v5-main'], ['bg-dock', '.v5-shell .v5-composer-dock', true], ['ov-slot', '#v5-overlay-slot'], ['ov-head', '.v5-task-ov-head'], ['ov-comp', '.v5-task-modal .v5-composer-dock'], ['ctx-slot', '#v5-ctx-slot'], ['rp-head', '#v5-rpanel .v5-rp-head'], ['rp-body', '#v5-rpanel .v5-rp-body'], ['settings-body', '.v5-backdrop[data-v5-close-modal="backdrop"] .v5-modal-body'], ['toast', '.v5-toast']]) {
        const el = root.querySelector(s); patchCache.set(k, el ? (outer ? el.outerHTML : el.innerHTML) : '');
      }
      patchCache.set('ov-body', root.querySelector('.v5-task-ov-inner')?.innerHTML ?? root.querySelector('.v5-task-ov-body')?.innerHTML ?? '');
    }
    const nextBg = (logsMode ? scrollElForLogs() : null) || root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    if (logsMode && (pendingLogsBottomKey === shellKey || logsPinnedBottom)) {
      snapLogsToBottom(nextBg);
      if (pendingLogsBottomKey === shellKey && hasLoadedLogsContent()) pendingLogsBottomKey = '';
    } else if (nextBg && sameShell) nextBg.scrollTop = bgTop;
    const nextOv = root.querySelector('.v5-task-ov-body');
    if (nextOv && sameOverlay) nextOv.scrollTop = ovTop;
    if (fid && (sameShell || sameOverlay)) { const nxt = root.querySelector(`#${CSS.escape(fid)}`); if (nxt) { nxt.focus(); try { nxt.setSelectionRange(ss, se); } catch {} } }
  }

  if (typeof window !== 'undefined' && window.addEventListener) {
    window.addEventListener('resize', () => { if (isLogsView() && logsPinnedBottom) snapLogsToBottom(scrollElForLogs()); });
    window.addEventListener('message', e => rightPanel.handleMessage(e));
  }
  if (typeof document !== 'undefined') document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === ',') { e.preventDefault(); ui.settingsOpen = !ui.settingsOpen; if (ui.settingsOpen) deps.ensureSettingsData?.(); render(true); }
    else if (e.key === 'Escape') {
      if (document.querySelector('dialog[open]')) return;
      if (ui.ctxMenu) { e.preventDefault(); ui.ctxMenu = null; render(true); }
      else if (ui.settingsOpen) { e.preventDefault(); ui.settingsOpen = false; render(true); }
      else if (ui.overlayTaskId) { e.preventDefault(); closeTaskOverlay(); }
      else if (ui.editingOwnerId) { e.preventDefault(); ui.editingOwnerId = 0; render(true); }
      else if (ui.drawerOpen) { e.preventDefault(); ui.drawerOpen = false; render(true); }
    }
  });
  parseHash(); applyBody();
  return {
    isActive: () => true, render, openTask, openTaskOverlay, closeTaskOverlay, openProject, openAgent, openAgentForTask, openSubagent, followUpTask, quoteText, getActiveProject,
    openFile: (path, opts) => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.openFile(path, opts); },
    openBrowser: url => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.setOpen(true, 'browser'); if (url) rightPanel.navigateBrowser(url); },
    openBrowserUrl: url => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.setOpen(true, 'browser'); if (url) rightPanel.navigateBrowser(url); },
    openRightPanel: tab => rightPanel.setOpen(true, tab || ''),
    closeRightPanel: () => rightPanel.setOpen(false),
    getTaskId: () => activeTaskId(),
    getFollowUpsFor: t => (t ? (sessFollowUps.get(sessionGroupKey(t)) || []) : []),
    openSettings: () => { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); render(true); },
    openRoute: r => { leaveCurrentTask(); ui.route = r; ui.drawerOpen = false; setHash(buildHash()); if (r === 'addons') loadMarket(); render(true); },
    openView: id => { leaveCurrentTask(); ui.route = 'view'; ui.viewId = id; ui.drawerOpen = false; setHash(buildHash()); render(true); },
    sync: () => {
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) {
          if (!ui.agentKey) { ui.agentKey = a.key; ui.agentRepId = a.rep.id; }
          loadSessionData(a.key, a.rep.id, true);
          if (rightPanel.isOpen() && rightPanel.getTab() === 'subagents' && ui.openSubId) {
            const curS = getMergedSubs(a).find(s => String(s.id) === String(ui.openSubId));
            if (curS && isSubWorking(curS)) loadSubTranscript(a.key, a.rep.id, ui.openSubId, curS);
          }
        }
      } else if (ui.route === 'task' && ui.taskId) {
        markVisitReadIfNeeded(ui.taskId);
        const t = deps.byId?.().get(ui.taskId);
        if (t && t.assignee !== 'owner' && !sessionSubs.has(sessionGroupKey(t))) loadSessionData(sessionGroupKey(t), t.id, false);
      }
      if (ui.overlayTaskId > 0) {
        markVisitReadIfNeeded(ui.overlayTaskId);
        const t = deps.byId?.().get(ui.overlayTaskId);
        if (t && t.assignee !== 'owner' && !sessionSubs.has(sessionGroupKey(t))) loadSessionData(sessionGroupKey(t), t.id, false);
      }
      render(false);
    },
    onHash: () => {
      const prevTask = activeTaskId(); parseHash(); const nextTask = activeTaskId();
      if (prevTask && nextTask !== prevTask) leaveTaskId(prevTask, nextTask);
      if (nextTask) { markVisitReadIfNeeded(nextTask); loadTask(nextTask); }
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) { loadSessionData(a.key, a.rep.id, true); if (ui.openSubId) loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(s => String(s.id) === String(ui.openSubId))); }
        else if (ui.agentRepId) loadSessionData(`t:${ui.agentRepId}`, ui.agentRepId, true);
      }
      render(true);
    },
  };
}
