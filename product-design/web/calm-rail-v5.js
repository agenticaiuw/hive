// Hive unified shell (Project -> Agent Session -> Task) + Structured Multi-Field Review.
import { isNeedsError, isPanelTaskUnread, reconcileLogDelivery, MAX_ATTACHMENT } from './chat.js';
import { cleanLabel, prettySlug, projectDisplayLabel, isNamedProject, isSecondaryProjectSubagent, sessionGroupKey, sortSessionSubagents, matchSubagentRef, stableSessionTitle, canonicalProjectSlug, ACTIVE_AGENT_STATUSES, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents, groupProjectAgents, mergeProjectSubagents, deriveProjectLead, groupProjectTasks, deriveViews, isBg, isSub, isSubError, isSubWorking, isSubOwnerWaiting, subNeedsLabel, isTaskOwnerWaiting, isExtTask, computeOwnerWaitCount, sessionTransferMeta, sessionRuntimeStatus, hasStructuredReviewFields, statusIconHtml, taskStatusIconHtml, formatTaskDurationCompact, agentStatusIconHtml, filterVisibleSessionTasks, isTaskDone, isTaskUnreadDone, isSubagentBackedWorking, activeBackingSubagent, parseSubagentTargetTaskIds, waitingBlockerLabel, sortDoneTasks, groupFollowUpThreads, buildTaskFilterTabs, effectiveTaskFilter, countTaskFilterBuckets, matchesTaskFilter, countAgentFilterBuckets, matchesAgentFilter, taskFilterEmptyText, loadSavedTaskFilter, saveTaskFilter, createUnreadReviewSession, renderUnreadStepperHtml, unreadShortcutDelta, filterShortcutIndex, isReviewUnreadShortcut, isFocusComposerShortcut, isToggleRightPanelShortcut, resolveAgentNavTarget, firstUnreadTaskId, TASK_FILTER_IDS, fileTypeIconSvg } from './calm-rail-v5-model.js';
import { renderRightPanelHtml, createRightPanelController, formatPickedElementPrompt, buildProjectFileTree, isNonRepoArtifactPath, extractSessionMentionedFiles, sanitizeSubagentText, sanitizeSubagentLogRows, getStructuredDraft, getStructuredSelectionSummary, isStructuredDetached, setStructuredDetached, structuredReviewHtml, bindStructuredReviewHandlers, renderContextMenuHtml, renderAlwaysOnOverviewHtml, renderAlwaysOnDetailHtml, renderCalmRailShellHtml } from './calm-rail-v5-right-panel.js';
import { buildComposerChips, renderInlineComposerHtml, readInlineComposerText, syncComposerDockChips, syncInlineEditorEmpty, handleInlineComposerKeydown, insertPlainTextIntoEditor, insertChipIntoEditor, removeChipNodeFromEditor, clearLiveComposer, getComposerFieldValue, isComposerEditorEl, saveEditorCaret, appendFilesToComposerList, uploadSessionFiles, revokeComposerPreviews, createMentionMenuController, readInlineFileMentions } from './composer-inline.js';
import { normalizePromptTrace, synthesizePromptTimeline, normalizeTimelineData, renderPromptTimelineHtml, extractStepFileInfo, isOptimisticPromptMatched } from './calm-rail-v5-timeline.js';
import { renderQuickOpenHtml, isQuickOpenShortcut, splitQuickOpenQuery, fuzzyFilterFiles } from './trace-craft.js';
export { cleanLabel, prettySlug, projectDisplayLabel, isNamedProject, isSecondaryProjectSubagent, sessionGroupKey, sortSessionSubagents, stableSessionTitle, canonicalProjectSlug, ACTIVE_AGENT_STATUSES, deriveProjects, sidebarRowMeta, deriveFolderProjects, deriveStandaloneSessions, deriveProjectAgents, groupProjectAgents, mergeProjectSubagents, deriveProjectLead, groupProjectTasks, deriveViews, isSubWorking, isSubOwnerWaiting, subNeedsLabel, isTaskOwnerWaiting, isExtTask, taskOutcomeAt, filterVisibleSessionTasks, isTaskNotStarted, isTaskInProgress, isTaskUnreadDone, isTaskDone, isSubagentBackedWorking, activeBackingSubagent, parseSubagentTargetTaskIds, waitingBlockerLabel, sortDoneTasks, groupFollowUpThreads, matchesTaskFilter, countTaskFilterBuckets, computeOwnerWaitCount, sessionTransferMeta, sessionRuntimeStatus, hasStructuredReviewFields, statusIconHtml, taskStatusIconHtml, formatTaskDurationCompact, agentStatusIconHtml, buildTaskFilterTabs, effectiveTaskFilter, normalizeReviewField, defaultStructuredAnswers, isStructuredReviewModified, validateStructuredReview, formatStructuredReviewSummary, buildStructuredReviewPayload, createOptimisticWaitingGuard, isUnreadQueueTask, buildUnreadTaskQueue, createUnreadReviewSession, isEditableKeyTarget, unreadShortcutDelta, filterShortcutIndex, isReviewUnreadShortcut, isFocusComposerShortcut, isToggleRightPanelShortcut, firstUnreadTaskId, renderUnreadStepperHtml, fileTypeIconSvg } from './calm-rail-v5-model.js';
export { renderRightPanelHtml, buildProjectFileTree, isNonRepoArtifactPath, extractSessionMentionedFiles, sanitizeSubagentText, sanitizeSubagentLogRows, renderContextMenuHtml, getStructuredDraft, getStructuredSelectionSummary, isStructuredDetached, setStructuredDetached, structuredReviewHtml, bindStructuredReviewHandlers, renderCalmRailShellHtml } from './calm-rail-v5-right-panel.js';
export { createDynamicTabsState, renderDynamicRpTabBarHtml, scopeStorageKey, defaultRpTabs, RP_TABS_KEY_PREFIX, RP_VALID_KINDS, prefetchTaskOutcomes, collectPrefetchTaskIds, adjacentPrefetchIds, patchTimelineListInPlace, createLocalOutbox, isTransientOutboxError } from './calm-rail-v5-tabs.js';
import { prefetchTaskOutcomes, collectPrefetchTaskIds, adjacentPrefetchIds, patchTimelineListInPlace, isTransientOutboxError, createOutboxController } from './calm-rail-v5-tabs.js';
export { normalizePromptTrace, synthesizePromptTimeline, normalizeTimelineData, renderPromptTimelineHtml, extractStepFileInfo } from './calm-rail-v5-timeline.js';
export { renderThoughtDisclosureHtml } from './trace-craft.js';
export { createWebDraftStore } from './composer-inline.js';

export function isTouchMobileDevice(win = globalThis) {
  if (!win) return false;
  if (win.matchMedia?.('(pointer: coarse)')?.matches) return true;
  return Boolean((('ontouchstart' in win) || (win.navigator?.maxTouchPoints || 0) > 0) && (Number(win.innerWidth) || 0) <= 900);
}
const isComposerInputEl = el => Boolean(el && (el.tagName === 'TEXTAREA' || el.classList?.contains?.('v5-comp-editor') || el.isContentEditable || el.getAttribute?.('contenteditable') === 'true'));
export function syncMobileComposerAttrs(doc = globalThis.document, win = globalThis) {
  if (!doc?.querySelectorAll) return;
  const hint = isTouchMobileDevice(win) ? 'enter' : 'send';
  for (const el of doc.querySelectorAll('.v5-comp-editor, #prompt, #v5-root textarea, .sr-textarea')) if (el.getAttribute?.('enterkeyhint') !== hint) el.setAttribute?.('enterkeyhint', hint);
}
export function syncVisualViewport({ win = globalThis, doc = globalThis.document, resetScroll = false, revealFocused = false } = {}) {
  const rootEl = doc?.documentElement; if (!win || !rootEl) return null;
  const vv = win.visualViewport, innerH = Number(win.innerHeight) || Number(rootEl.clientHeight) || 0, h = vv && Number(vv.height) > 0 ? Math.round(vv.height) : innerH, top = vv ? Math.max(0, Math.round(vv.offsetTop || 0)) : 0, kbInset = innerH > 0 && h > 0 ? Math.max(0, Math.round(innerH - h - top)) : 0, kbOpen = kbInset > 60, prev = rootEl._v5Vv || (rootEl._v5Vv = {});
  if (rootEl.style?.setProperty) {
    for (const [k, v] of [...(h > 0 ? [['--vv-h', `${h}px`]] : []), ['--vv-top', `${top}px`], ['--kb-inset', `${kbInset}px`]]) if (prev[k] !== v) { rootEl.style.setProperty(k, v); prev[k] = v; }
  }
  if (prev.kb !== kbOpen) { rootEl.classList?.toggle?.('hive-kb-open', kbOpen); prev.kb = kbOpen; }
  const ae = doc.activeElement, allowReset = resetScroll === true || (resetScroll === 'ifKeyboard' && (kbOpen || isComposerInputEl(ae)));
  if (allowReset && ((Number(win.scrollY) || 0) > 0 || (Number(win.scrollX) || 0) > 0 || top > 0)) try { win.scrollTo?.(0, 0); } catch {}
  if (revealFocused && isComposerInputEl(ae)) try { (ae.closest?.('.v5-composer-dock, #ask') || ae).scrollIntoView?.({ block: 'nearest', inline: 'nearest' }); } catch {}
  return { height: h, offsetTop: top, kbInset };
}
let vvTimers = [];
export function bindVisualViewport(win = globalThis, doc = globalThis.document) {
  if (!win || !doc || doc.__hiveVvBound) return;
  doc.__hiveVvBound = true;
  const run = (reveal = true) => {
    for (const t of vvTimers) clearTimeout(t);
    vvTimers = []; syncVisualViewport({ win, doc, resetScroll: true, revealFocused: reveal });
    if (typeof setTimeout === 'function') for (const ms of [80, 250]) vvTimers.push(setTimeout(() => syncVisualViewport({ win, doc, resetScroll: true, revealFocused: reveal }), ms));
  };
  win.__hiveSyncViewport = () => run(true);
  win.visualViewport?.addEventListener?.('resize', () => syncVisualViewport({ win, doc, revealFocused: true }), { passive: true });
  win.visualViewport?.addEventListener?.('scroll', () => syncVisualViewport({ win, doc, resetScroll: 'ifKeyboard' }), { passive: true });
  win.addEventListener?.('resize', () => syncVisualViewport({ win, doc, revealFocused: true }), { passive: true });
  win.addEventListener?.('pageshow', () => run(true));
  win.addEventListener?.('focus', () => run(true));
  doc.addEventListener?.('visibilitychange', () => { if (!doc.hidden) run(true); });
  doc.addEventListener?.('focusin', e => { if (isComposerInputEl(e?.target)) { syncMobileComposerAttrs(doc, win); run(true); } });
  doc.addEventListener?.('focusout', e => { if (isComposerInputEl(e?.target) && typeof setTimeout === 'function') setTimeout(() => syncVisualViewport({ win, doc }), 80); });
  syncVisualViewport({ win, doc });
}
export async function uploadAttachmentWithProgress(item, { api, onProgress } = {}) {
  if (!item) return '';
  if (item.path) return item.path;
  const nodeParam = isTouchMobileDevice() || (typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '')) ? '&node=mobile' : '';
  const url = `/api/files?name=${encodeURIComponent(item.name || 'Attachment')}${nodeParam}`;
  if (typeof XMLHttpRequest === 'function') {
    return await new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest(); item._xhr = xhr;
      xhr.open('POST', url, true); xhr.setRequestHeader?.('content-type', item.file?.type || 'application/octet-stream');
      if (xhr.upload) xhr.upload.onprogress = ev => onProgress?.(ev?.lengthComputable && ev.total > 0 ? Math.min(99, Math.max(0, Math.round((ev.loaded / ev.total) * 100))) : null);
      xhr.onload = () => { item._xhr = null; let r = {}; try { r = JSON.parse(xhr.responseText || '{}'); } catch {} (xhr.status >= 200 && xhr.status < 300 && r?.path) ? resolve(r.path) : reject(new Error(r?.error || `Could not upload ${item.name} (${xhr.status || 'error'})`)); };
      xhr.onerror = () => { item._xhr = null; reject(new Error(`Could not upload ${item.name}`)); };
      xhr.onabort = () => { item._xhr = null; reject(new Error('Upload cancelled')); };
      xhr.send(item.file);
    });
  }
  onProgress?.(null);
  const data = item.file?.data || await new Promise((resolve, reject) => { const r = new FileReader(); r.onload = () => resolve(String(r.result || '').split(',')[1] || ''); r.onerror = () => reject(new Error(`Could not read ${item.name}`)); r.readAsDataURL(item.file); });
  const res = await api(url, { data });
  if (!res?.path) throw new Error(`Could not upload ${item.name}`);
  return res.path;
}
const decorateAttChipHtml = (html, item, idx, target, esc) => {
  if (!item || (!item.preview && item.uploadState !== 'uploading' && item.uploadState !== 'error')) return html;
  const tAttr = target !== 'session' ? ` data-v5-att-target="${esc(target)}"` : '', thumb = item.preview ? `<img class="v5-att-thumb" src="${esc(item.preview)}" alt="">` : '';
  const pctTxt = typeof item.progress === 'number' ? `Uploading ${item.progress}%` : 'Uploading…';
  const prog = item.uploadState === 'uploading' ? `<span class="v5-att-prog" role="status"><span class="v5-att-bar"><i style="width:${typeof item.progress === 'number' ? item.progress : 35}%"></i></span><span>${esc(pctTxt)}</span></span>` : (item.uploadState === 'error' ? `<span class="v5-att-err">Failed</span><button type="button" class="v5-att-retry" data-v5-att-retry="${idx}"${tAttr}>Retry</button>` : '');
  const cls = item.uploadState === 'uploading' ? ' v5-att-chip is-uploading' : (item.uploadState === 'error' ? ' v5-att-chip is-upload-err' : ' v5-att-chip');
  return html.replace(/^(<span class="[^"]*)/, `$1${cls}`).replace('>', `>${thumb}`).replace('<button type="button" class="att-x"', `${prog}<button type="button" class="att-x"`);
};

export function createCalmRailV5Controller(deps) {
  let market = null, root = null, filePicker = null, activeAttachTarget = 'session', markedVisitTaskId = 0, lastShellKey = '', lastOverlayKey = '', lastTaskLimitKey = '', lastRenderedShellHtml = '', scrolledTimelineKey = '', patchCache = new Map(), unreadNav = createUnreadReviewSession();
  const sessionLogs = new Map(), sessionSubs = new Map(), sessionLoading = new Set(), sessionPendingRefresh = new Set(), sessionLogsHtmlCache = new Map(), subTranscripts = new Map();
  const timelineByScope = new Map(), optimisticPromptsByScope = new Map(), lastTimelineTailByScope = new Map(), timelineLoading = new Set(), timelineLoadingOlder = new Set(), expandedTraces = new Set(), expandedSteps = new Set(), expandedReplies = new Set(), traceCache = new Map();
  let orchestratorLogs = [], orchestratorLoading = false;
  const makeClientMsgId = () => (globalThis.crypto?.randomUUID ? globalThis.crypto.randomUUID() : `w-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`);
  const setScopeOpt = (sk, list) => { if (list.length) optimisticPromptsByScope.set(sk, list); else optimisticPromptsByScope.delete(sk); };
  const pushOptimistic = (scopeKey, text, batch, cid, fu = null) => { const sk = String(scopeKey || '').trim(), optId = `opt:${cid}`; if (!sk) return optId; const list = optimisticPromptsByScope.get(sk) || []; list.push({ id: optId, client_msg_id: cid, at: Date.now(), text, who: 'owner', followup_task_id: fu?.id || 0, followup_task_title: fu?.title || '', attachments: (batch || []).map(it => ({ name: it.name || 'Attachment', url: it.preview || it.path || '', path: it.path || '', is_image: Boolean(it.isImage || it.preview) })), tasks: [], replies: [], trace_summary: { has_trace: false }, _optimistic: true, _batch: batch }); optimisticPromptsByScope.set(sk, list); return optId; };
  const dropOptimistic = (scopeKey, optId, revoke = false) => { const sk = String(scopeKey || '').trim(), list = optimisticPromptsByScope.get(sk) || []; setScopeOpt(sk, list.filter(p => { if (p.id !== optId) return true; if (revoke && p._batch) revokeComposerPreviews(p._batch); return false; })); };
  const reconcileOptimisticPrompts = (sk, serverPrompts = []) => { const list = optimisticPromptsByScope.get(sk) || []; if (!list.length) return false; const nowTs = Date.now(), next = list.filter(op => { const m = isOptimisticPromptMatched(op, serverPrompts); if (m) outboxCtl.onMatched(op); const prune = (!op._offlineQueued && (nowTs - Number(op.at || 0)) > 180_000) || m; if (prune && op._batch) revokeComposerPreviews(op._batch); return !prune; }); setScopeOpt(sk, next); return next.length !== list.length; };
  const scrollTimelineToLatest = (force = false) => {
    if (ui.route !== 'agent' || ui.overlayTaskId > 0 || effectiveTaskFilter(ui.agentTaskFilter) !== 'prompts') return;
    const sc = root?.querySelector?.('.v5-agent-scroll'); if (!sc) return;
    const sk = filterScopeKey(), dist = Math.max(0, Number(sc.scrollHeight || 0) - Number(sc.scrollTop || 0) - Number(sc.clientHeight || 0));
    if (!force && scrolledTimelineKey === sk && dist > 160) return;
    sc.scrollTop = sc.scrollHeight; scrolledTimelineKey = sk;
    if (typeof requestAnimationFrame === 'function') requestAnimationFrame(() => { const s2 = root?.querySelector?.('.v5-agent-scroll'); if (s2 && ui.route === 'agent' && !ui.overlayTaskId && effectiveTaskFilter(ui.agentTaskFilter) === 'prompts') s2.scrollTop = s2.scrollHeight; });
  };
  const cachedLogsHtml = (cacheKey, rows, rep = null) => {
    if (!deps.renderSessionLogs) return '';
    const arr = Array.isArray(rows) ? rows : [], last = arr.at(-1);
    let dlv = '';
    for (const r of arr) if (r && String(r.who || '').startsWith('owner') && r.delivery) dlv += `${r.id}:${r.delivery},`;
    const sig = `${rep?.id || 0}|${rep?.status || ''}|${rep?.project || ''}|${rep?.agent_role || ''}|${rep?.agent_name || ''}|${rep?.mode || ''}|${arr.length}|${arr[0]?.id || 0}|${last?.id || 0}|${String(last?.text || '').length}|${dlv}`;
    const hit = sessionLogsHtmlCache.get(cacheKey);
    if (hit && hit.sig === sig) return hit.html;
    const html = rep ? deps.renderSessionLogs(arr, rep) : deps.renderSessionLogs(arr);
    sessionLogsHtmlCache.set(cacheKey, { sig, html });
    return html;
  };
  const sessDrafts = new Map(), sessFiles = new Map(), sessFollowUps = new Map(), sessQuotes = new Map(), sessElements = new Map(), sessMentions = new Map(), filterMem = new Map(), savedCaretByKey = new Map();
  const selectedClarifyOpt = new Map(), expandedThreads = new Set(), collapsedThreads = new Set();
  const invalidateComposerCache = () => { for (const k of ['ov-comp', 'ov-slot', 'bg-dock', 'bg-main-canvas', 'bg-main']) patchCache.delete(k); lastRenderedShellHtml = ''; };
  const liveEditorForKey = key => {
    if (!root?.querySelector) return null;
    if (key === '__home__') return root.querySelector('#v5-compose-inp');
    if (key.startsWith('__lead__:')) return root.querySelector('#v5-lead-start-inp');
    if (key.startsWith('task:') && ui.overlayTaskId) return root.querySelector('#v5-task-canvas #v5-session-inp') || root.querySelector('#v5-session-inp');
    return root.querySelector('#v5-session-inp');
  };
  const ui = { route: 'home', railTab: 'projects', projectSlug: '', projFilter: 'prompts', projQuery: '', agentKey: '', agentRepId: 0, agentTab: 'tasks', agentTaskFilter: 'prompts', taskLimit: 60, openSubId: '', taskId: 0, overlayTaskId: 0, alwaysOnId: '', viewId: 'notes', viewLens: 'list', viewQuery: '', addonsTab: 'installed', expKey: '', openAprId: '', addingObj: false, showQuiet: false, showAllReview: false, settingsOpen: false, quickOpen: false, quickOpenQuery: '', quickOpenIdx: 0, drawerOpen: false, ctxMenu: null, transferringTaskId: 0, transferStatusText: '', toast: null };
  const getActiveProject = () => {
    const a = findAgent();
    return String(a?.projectSlug || ui.projectSlug || '').trim();
  };
  const getScopeKey = () => getActiveProject() || ui.agentKey || 'global';
  const getProjectBaseDir = slug => {
    const sl = String(slug || getActiveProject() || '').trim().toLowerCase();
    const p = sl ? (deps.getState?.()?.projects || []).find(x => String(x?.slug || '').toLowerCase() === sl) : null;
    return String(p?.path || p?.vm_path || '').trim();
  };
  const rightPanel = createRightPanelController({
    api: deps.api,
    getProjectSlug: getActiveProject,
    getScopeKey,
    getBaseDir: getProjectBaseDir,
    getSessionTasks: () => {
      const st = deps.getState?.() || {}, proj = getActiveProject(), a = findAgent(), byIdMap = new Map();
      for (const t of a?.tasks || []) if (t?.id) byIdMap.set(t.id, t);
      if (isNamedProject(proj)) for (const t of st.tasks || []) if (t?.id && canonicalProjectSlug(t.project, st.projects || []) === proj) byIdMap.set(t.id, t);
      return [...byIdMap.values()];
    },
    getSessionSubagents: () => getMergedSubs(findAgent()),
    resolveStepDiff: sk => { const [pid, sid] = String(sk || '').split(':'); return traceCache.get(pid)?.data?.steps?.find(s => String(s?.id || '') === sid)?.diff || ''; },
    openLightbox: deps.openLightbox,
    onOpenInteractive: () => { if (ui.overlayTaskId) closeTaskOverlay(); },
    onActivateSubagent: sid => { ui.openSubId = sid || ''; const a = findAgent(); if (a && sid) loadSubTranscript(a.key, a.rep.id, sid, getMergedSubs(a).find(x => matchSub(x, sid))); },
    onFilesLoaded: () => { const st = mentionMenu.getState(); if (st.editor && /@\S*$/.test(readInlineComposerText(st.editor))) mentionMenu.update(st.editor); },
    onQuote: snippet => quoteText(snippet),
    onElementPicked: picked => pickElement(picked),
    onRender: force => render(force),
    onToast: t => { ui.toast = t; render(true); },
  });
  const getQuickOpenFiles = () => {
    const seen = new Set(), out = [];
    for (const f of [...rightPanel.getProjectFiles(), ...rightPanel.getProjectArtifacts(), ...rightPanel.getMentionedFiles()]) {
      const p = String(f?.path || f?.relPath || '').trim(), k = p.toLowerCase();
      if (p && !seen.has(k)) { seen.add(k); out.push(f); }
    }
    return out;
  };
  const openQuickOpen = () => {
    mentionMenu.close();
    ui.quickOpen = true; ui.quickOpenQuery = ''; ui.quickOpenIdx = 0; ui.ctxMenu = null;
    rightPanel.ensureProjectFiles();
    render(true);
    setTimeout(() => root?.querySelector?.('#v5-qopen-inp')?.focus?.(), 0);
  };
  const pickQuickOpen = (idx = ui.quickOpenIdx) => {
    const { filterQuery, line, lineEnd } = splitQuickOpenQuery(ui.quickOpenQuery);
    const hits = fuzzyFilterFiles(getQuickOpenFiles(), filterQuery, 16);
    const hit = hits[Math.max(0, Math.min(Number(idx) || 0, hits.length - 1))];
    if (!hit) return false;
    ui.quickOpen = false;
    if (ui.overlayTaskId) closeTaskOverlay();
    rightPanel.openFile(hit.path, { ...(line ? { line } : {}), ...(lineEnd ? { lineEnd } : {}) });
    return true;
  };
  const mentionKeyForEditor = ed => ed?.id === 'v5-compose-inp' ? '__home__' : (ed?.id === 'v5-lead-start-inp' ? `__lead__:${ed.closest?.('form')?.dataset?.v5ProjSlug ?? ui.projectSlug ?? ''}` : (Number(ed?.closest?.('form')?.dataset?.v5AssocTask || 0) > 0 ? taskDraftKey(Number(ed.closest('form').dataset.v5AssocTask)) : composerDraftKey()));
  const mentionMenu = createMentionMenuController({
    getFiles: getQuickOpenFiles,
    allowFiles: () => isNamedProject(getActiveProject()) || getQuickOpenFiles().length > 0,
    esc: deps.esc, renderItemIcon: fileTypeIconSvg,
    onPickFile: (item, ed) => { const k = mentionKeyForEditor(ed); if (k && item?.path) { const cur = sessMentions.get(k) || []; if (!cur.includes(item.path)) sessMentions.set(k, [...cur, item.path]); } invalidateComposerCache(); },
    onPickCommand: () => invalidateComposerCache(),
  });

  let rootBound = false;
  const taskDraftKey = tid => `task:${+tid}`;
  const composerDraftKey = (fallbackAgent = null) => {
    const tid = activeTaskId();
    if (tid > 0) {
      const t = deps.byId?.().get(tid) || (deps.getState?.()?.tasks || []).find(x => +x.id === tid);
      if (!t || t.assignee !== 'owner') return taskDraftKey(tid);
    }
    return (fallbackAgent || findAgent())?.key || '';
  };
  const attachKeyFor = (target = activeAttachTarget) => target === 'home' ? '__home__' : target === 'lead' ? `__lead__:${ui.projectSlug || ''}` : composerDraftKey();
  const ensureFilePicker = () => {
    if (typeof document === 'undefined' || typeof document.createElement !== 'function') return null;
    if (filePicker && filePicker.isConnected) return filePicker;
    filePicker = document.getElementById?.('v5-file-picker') || null;
    if (!filePicker) {
      filePicker = Object.assign(document.createElement('input'), { id: 'v5-file-picker', type: 'file', multiple: true, tabIndex: -1 });
      filePicker.setAttribute?.('aria-hidden', 'true');
      if (filePicker.style) Object.assign(filePicker.style, { position: 'fixed', left: '-9999px', top: '0', width: '1px', height: '1px', opacity: '0', pointerEvents: 'none' });
      document.body?.append?.(filePicker);
    }
    if (!filePicker._v5Bound) {
      filePicker._v5Bound = true;
      filePicker.addEventListener?.('change', () => { const picked = filePicker.files?.length ? [...filePicker.files] : [], key = attachKeyFor(activeAttachTarget); if (key && picked.length) addSessionFiles(key, picked); try { filePicker.value = ''; } catch {} });
    }
    return filePicker;
  };
  const ensureRoot = () => { if (typeof document === 'undefined') return null; root ||= document.getElementById('v5-root'); if (!root) { root = document.createElement('div'); root.id = 'v5-root'; document.body.append(root); } ensureFilePicker(); if (root && !rootBound) { rootBound = true; bindRoot(); } return root; };
  const isLegacyMode = () => typeof location !== 'undefined' && new URLSearchParams(location.search || '').get('legacy') === '1';
  const applyBody = () => { if (typeof document === 'undefined' || isLegacyMode()) return; document.body.classList.add('v5-on'); const r = ensureRoot(); if (r) r.hidden = false; };
  const setHash = h => { try { history.replaceState(null, '', h); } catch {} };
  const activeTaskId = () => Number(ui.overlayTaskId || (ui.route === 'task' ? ui.taskId : 0) || 0);
  function findAgent(key = ui.agentKey, repId = ui.agentRepId) {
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
  }
  const leaveTaskId = (id, nextId = 0) => { const num = +id || 0; if (num && num !== +nextId) { deps.markTaskReadOnLeave?.(num); if (markedVisitTaskId === num) markedVisitTaskId = 0; } };
  const leaveCurrentTask = (nextTaskId = 0) => { if (ui.overlayTaskId) { leaveTaskId(ui.overlayTaskId, nextTaskId); ui.overlayTaskId = 0; unreadNav.reset(); } if (ui.route === 'task' && ui.taskId) leaveTaskId(ui.taskId, nextTaskId); };
  const markVisitReadIfNeeded = id => { const num = +id || 0; if (!num || markedVisitTaskId === num || !deps.byId?.().has(num)) return; markedVisitTaskId = num; deps.markTaskRead?.(num); };
  const buildHash = () => {
    if (ui.overlayTaskId > 0) return `#task=${ui.overlayTaskId}`;
    const p = new URLSearchParams();
    let base = '#';
    if (ui.route === 'task' && ui.taskId) base = `#task=${ui.taskId}`;
    else if (ui.route === 'agent') {
      base = isNamedProject(ui.projectSlug) ? `#project/${encodeURIComponent(ui.projectSlug)}` : `#agent/${encodeURIComponent(ui.agentKey || '')}`;
      if (ui.openSubId) p.set('sub', ui.openSubId);
    } else if (ui.route === 'project') base = `#project/${encodeURIComponent(ui.projectSlug || 'general')}`;
    else if (ui.route === 'view') base = `#view/${encodeURIComponent(ui.viewId || 'notes')}`;
    else if (ui.route === 'alwayson_agent') base = `#alwayson/${encodeURIComponent(ui.alwaysOnId || 'orchestrator')}`;
    else if (ui.route !== 'home') base = `#${ui.route}`;
    const qs = p.toString();
    return qs ? `${base}?${qs}` : base;
  };
  const getMergedSubs = a => !a ? [] : (isNamedProject(a.projectSlug) ? deriveProjectLead(a.projectSlug, deps.getState?.() || {}, sessionSubs.get(a.key) || []).secondarySubagents : sortSessionSubagents(sessionSubs.get(a.key) || []));
  const matchSub = matchSubagentRef;

  const loadSessionData = (key, repId, force = false, queueIfBusy = force) => {
    const id = Number(repId) || Number(findAgent(key)?.rep?.id || 0);
    if (!id || !key) return;
    if (sessionLoading.has(key)) { if (queueIfBusy) sessionPendingRefresh.add(key); return; }
    const prevRows = sessionLogs.get(key) || [];
    if (!force && prevRows.length > 0 && sessionSubs.has(key)) return;
    const after = prevRows.length ? (Number(prevRows.at(-1)?.id) || 0) : 0;
    sessionLoading.add(key);
    deps.api(`/api/tasks/${id}?session=1&after=${after}`).then(r => {
      let changed = false;
      if (Array.isArray(r?.log)) {
        const cur = sessionLogs.get(key) || [], seen = after > 0 ? new Set(cur.map(x => x.id)) : null;
        const fresh = seen ? r.log.filter(x => !seen.has(x.id)) : r.log;
        if (!seen || fresh.length) { const merged = seen ? [...cur, ...fresh] : fresh; if (r?.delivery_state) reconcileLogDelivery(merged, r.delivery_state); sessionLogs.set(key, merged); changed = true; }
        else if (r?.delivery_state && reconcileLogDelivery(cur, r.delivery_state)) changed = true;
      } else if (!sessionLogs.has(key)) { sessionLogs.set(key, []); changed = true; }
      else if (r?.delivery_state && reconcileLogDelivery(sessionLogs.get(key), r.delivery_state)) changed = true;
      if (Array.isArray(r?.subagents)) { const nextSubs = sortSessionSubagents(r.subagents); if (JSON.stringify(sessionSubs.get(key) || null) !== JSON.stringify(nextSubs)) changed = true; sessionSubs.set(key, nextSubs); }
      else if (!sessionSubs.has(key)) { sessionSubs.set(key, []); changed = true; }
      if (changed) render(false);
    }).catch(() => {}).finally(() => { sessionLoading.delete(key); if (sessionPendingRefresh.delete(key)) loadSessionData(key, id, true); });
  };

  const loadPromptTimeline = (scopeKey, { slug = '', repId = 0, force = false, beforeAt = 0 } = {}) => {
    const sk = String(scopeKey || '').trim(), base = isNamedProject(slug) ? `/api/projects/${encodeURIComponent(slug)}/timeline` : (Number(repId) > 0 ? `/api/tasks/${Number(repId)}/timeline` : '');
    const busy = beforeAt > 0 ? timelineLoadingOlder : timelineLoading;
    if (!sk || !base || busy.has(sk) || (!force && !beforeAt && timelineByScope.has(sk))) return;
    busy.add(sk);
    deps.api(beforeAt > 0 ? `${base}?before_at=${encodeURIComponent(beforeAt)}` : base).then(r => {
      const inc = Array.isArray(r?.prompts) ? r.prompts : [], prev = timelineByScope.get(sk);
      if (beforeAt > 0 && Array.isArray(prev?.prompts)) {
        const seen = new Set(inc.map(x => String(x?.id || '')));
        scrolledTimelineKey = sk;
        timelineByScope.set(sk, { ...prev, ...r, prompts: [...inc, ...prev.prompts.filter(x => !seen.has(String(x?.id || '')))] });
        return render(true);
      }
      const next = { ...(r || {}), prompts: inc, has_more: Boolean(r?.has_more), next_before_at: Number(r?.next_before_at || 0) };
      const changed = JSON.stringify(prev || null) !== JSON.stringify(next);
      const prunedOpt = reconcileOptimisticPrompts(sk, inc);
      const tailId = String(inc.at(-1)?.id || ''), prevTail = lastTimelineTailByScope.get(sk) || '';
      if (tailId) lastTimelineTailByScope.set(sk, tailId);
      const sc0 = root?.querySelector?.('.v5-agent-scroll'), wasNearBottom = !sc0 || (Number(sc0.scrollHeight || 0) - Number(sc0.scrollTop || 0) - Number(sc0.clientHeight || 0)) <= 160;
      const shouldSnap = Boolean(tailId && tailId !== prevTail && (scrolledTimelineKey !== sk || wasNearBottom));
      timelineByScope.set(sk, next);
      if (changed || prunedOpt) render(false);
      if (shouldSnap && filterScopeKey() === sk) scrollTimelineToLatest(true);
    }).catch(() => { if (filterScopeKey() === sk) render(false); }).finally(() => busy.delete(sk));
  };
  const loadPromptTrace = promptId => {
    const pid = String(promptId || '').trim(); if (!pid) return;
    const prev = traceCache.get(pid), a = findAgent();
    if (pid.startsWith('syn:')) {
      const logs = a ? (sessionLogs.get(a.key) || []) : [];
      traceCache.set(pid, { loading: false, data: normalizePromptTrace({ steps: logs.filter(l => l && ['tool-item', 'tool', 'command', 'files', 'thinking'].includes(l.who)), subagents: getMergedSubs(a) }) });
      return render(true);
    }
    traceCache.set(pid, { loading: !prev?.data, data: prev?.data || null }); render(true);
    const qs = new URLSearchParams();
    if (isNamedProject(ui.projectSlug)) qs.set('project', ui.projectSlug);
    else if (a?.rep?.id || ui.agentRepId) qs.set('task_id', String(a?.rep?.id || ui.agentRepId));
    deps.api(`/api/prompts/${encodeURIComponent(pid)}/trace${qs.toString() ? `?${qs}` : ''}`).then(r => { traceCache.set(pid, { loading: false, data: normalizePromptTrace(r || {}) }); render(true); }).catch(() => { traceCache.set(pid, { loading: false, data: prev?.data || { thinking: [], steps: [], subagents: [] } }); render(true); });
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
      ui.agentTab = 'tasks';
      ui.agentTaskFilter = loadSavedTaskFilter(`agent:${ui.agentKey}`, filterMem);
      ui.openSubId = params.get('sub') || '';
      if (ui.openSubId) rightPanel.setOpen(true, 'subagents');
    }
    else if (sm) {
      ui.route = 'agent'; ui.agentRepId = +sm[1]; ui.projectSlug = '';
      const t = deps.byId?.().get(+sm[1]); ui.agentKey = t ? sessionGroupKey(t) : '';
      ui.agentTab = 'tasks';
      ui.agentTaskFilter = loadSavedTaskFilter(ui.agentKey ? `agent:${ui.agentKey}` : 'general', filterMem);
      ui.openSubId = '';
    }
    else if (pm) {
      const raw = decodeURIComponent(pm[1]), slug = raw === 'general' ? '' : canonicalProjectSlug(raw, deps.getState?.()?.projects || []);
      ui.projectSlug = slug;
      if (isNamedProject(slug)) {
        const lead = deriveProjectLead(slug, deps.getState?.() || {});
        ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = lead.leadAgent?.rep?.id || 0;
        ui.agentTab = 'tasks';
        ui.agentTaskFilter = loadSavedTaskFilter(`project:${slug}`, filterMem);
        ui.openSubId = params.get('sub') || '';
        if (ui.openSubId) rightPanel.setOpen(true, 'subagents');
      } else {
        ui.projFilter = loadSavedTaskFilter(`project:${slug || 'general'}`, filterMem);
        ui.route = 'project';
      }
    }
    else if (vm) { ui.route = 'view'; ui.viewId = decodeURIComponent(vm[1]); }
    else if (baseHash === '#home') ui.route = 'home';
    else if (baseHash === '#addons') ui.route = 'addons';
    else if (baseHash.startsWith('#alwayson/')) { ui.route = 'alwayson_agent'; ui.alwaysOnId = decodeURIComponent(baseHash.slice('#alwayson/'.length)); }
    else if (baseHash === '#alwayson') { ui.route = 'alwayson'; ui.alwaysOnId = ''; }
    else if (!baseHash || baseHash === '#') ui.route = 'home';
  };

  const prefetch = ids => deps.fetchOutcome && prefetchTaskOutcomes(ids, deps.fetchOutcome, { isCached: deps.isOutcomeCached });
  const loadTask = id => {
    deps.fetchOutcome?.(id);
    const st = deps.getState?.() || {}, t = deps.byId?.().get(+id);
    if (t && t.assignee !== 'owner') loadSessionData(sessionGroupKey(t), t.id, false);
    prefetch(adjacentPrefetchIds(id, unreadNav.isActive() ? unreadNav.snapshot(st.tasks || [], st.projects || []).queue : [], findAgent()?.tasks || st.tasks || []));
  };
  const loadMarket = () => { if (!market) deps.api('/api/addons/marketplace').then(r => { market = r?.addons || []; render(); }).catch(() => { market = []; }); };
  const loadOrchestratorLogs = () => {
    if (orchestratorLoading) return;
    orchestratorLoading = true;
    deps.api('/api/orchestrator?page=recent&tail=80').then(r => {
      orchestratorLogs = Array.isArray(r) ? r : (Array.isArray(r?.log) ? r.log : []);
      render(true);
    }).catch(() => {}).finally(() => { orchestratorLoading = false; });
  };

  const filterScopeKey = () => ui.route === 'project' ? `project:${ui.projectSlug || 'general'}` : (isNamedProject(ui.projectSlug) ? `project:${ui.projectSlug}` : (ui.agentKey ? `agent:${ui.agentKey}` : 'general'));
  const openProject = rawSlug => {
    leaveCurrentTask();
    scrolledTimelineKey = '';
    const st = deps.getState?.() || {}, canon = canonicalProjectSlug(rawSlug, st.projects || []);
    ui.projectSlug = canon; ui.projQuery = ''; ui.taskLimit = 60; ui.drawerOpen = false; ui.ctxMenu = null;
    if (isNamedProject(canon)) {
      const lead = deriveProjectLead(canon, st);
      ui.route = 'agent'; ui.agentKey = lead.leadAgent?.key || ''; ui.agentRepId = Number(lead.leadAgent?.rep?.id || 0);
      ui.agentTab = 'tasks'; ui.agentTaskFilter = loadSavedTaskFilter(`project:${canon}`, filterMem); ui.openSubId = '';
      setHash(buildHash());
      if (lead.leadAgent) { loadSessionData(lead.leadAgent.key, lead.leadAgent.rep.id, true); prefetch(collectPrefetchTaskIds(lead.leadAgent.tasks, 8)); }
      loadPromptTimeline(`project:${canon}`, { slug: canon, repId: ui.agentRepId, force: false });
    } else {
      ui.projFilter = loadSavedTaskFilter(`project:${canon || 'general'}`, filterMem);
      ui.route = 'project';
      setHash(buildHash());
      prefetch(collectPrefetchTaskIds((st.tasks || []).filter(t => canonicalProjectSlug(t?.project, st.projects || []) === canon), 8));
    }
    rightPanel.syncProject(canon, canon || ui.agentKey || 'global');
    render(true);
  };

  const openAgent = (key, repId = 0, _tab = 'tasks', subId = '') => {
    const a = findAgent(key, repId);
    const k = a?.key || key;
    if (!k) return;
    leaveCurrentTask();
    scrolledTimelineKey = '';
    ui.route = 'agent'; ui.agentKey = k; ui.agentRepId = Number(a?.rep?.id || repId || 0);
    ui.agentTab = 'tasks';
    if (a) ui.projectSlug = a.projectSlug;
    ui.agentTaskFilter = loadSavedTaskFilter(isNamedProject(ui.projectSlug) ? `project:${ui.projectSlug}` : `agent:${k}`, filterMem);
    ui.taskLimit = 60; ui.openSubId = subId || ''; ui.drawerOpen = false; ui.ctxMenu = null;
    setHash(buildHash());
    loadSessionData(k, ui.agentRepId, true);
    prefetch(collectPrefetchTaskIds(a?.tasks || [], 8));
    loadPromptTimeline(isNamedProject(ui.projectSlug) ? `project:${ui.projectSlug}` : `agent:${k}`, { slug: ui.projectSlug, repId: ui.agentRepId, force: false });
    rightPanel.syncProject(ui.projectSlug, ui.projectSlug || k || 'global');
    if (ui.openSubId) {
      const s = getMergedSubs(a).find(x => matchSub(x, ui.openSubId));
      if (s?.id) ui.openSubId = s.id;
      rightPanel.openSubagentTab(ui.openSubId, cleanLabel(s?.name || 'Subagent'));
      loadSubTranscript(k, ui.agentRepId, ui.openSubId, s);
    }
    render(true);
  };

  const openAgentForTask = (id, tab = 'tasks') => {
    const target = resolveAgentNavTarget(id, deps.getState?.(), { byId: deps.byId?.(), sessionSubs, tab });
    if (!target) return;
    if (ui.overlayTaskId) closeTaskOverlay();
    if (target.kind === 'overlay') return openTaskOverlay(target.taskId);
    if (target.kind === 'live_sub') { const pa = findAgent(target.key, 0); return openAgent(target.key, pa?.rep?.id || 0, 'tasks', target.subId); }
    if (target.kind === 'unknown') {
      leaveCurrentTask(); ui.route = 'agent'; ui.agentRepId = target.taskId; ui.agentKey = ''; ui.projectSlug = ''; ui.agentTab = 'tasks'; ui.openSubId = ''; setHash(`#session=${target.taskId}`); loadSessionData(`t:${target.taskId}`, target.taskId, true); return render(true);
    }
    return openAgent(target.key, target.repId, target.tab, target.subId || '');
  };

  const openTaskOverlay = (id, keepSnap = false) => {
    const num = +id || 0; if (!num) return;
    const st = deps.getState?.() || {}, tasks = st.tasks || [], projs = st.projects || [];
    if (!keepSnap || !unreadNav.isActive()) unreadNav.open(num, tasks, projs, { preferredProjectSlug: ui.route === 'home' ? '' : (ui.projectSlug || getActiveProject()), preferredAgentKey: ui.route === 'agent' ? ui.agentKey : '' });
    else unreadNav.focus(num, tasks, projs);
    if (ui.overlayTaskId && +ui.overlayTaskId !== num) leaveTaskId(ui.overlayTaskId, num);
    ui.overlayTaskId = num; ui.drawerOpen = false; ui.ctxMenu = null; if (markedVisitTaskId === num) markedVisitTaskId = 0;
    setHash(buildHash()); markVisitReadIfNeeded(num); loadTask(num); render(true);
  };
  const stepUnread = delta => {
    const st = deps.getState?.() || {}, tasks = st.tasks || [], projs = st.projects || [];
    const targetId = unreadNav.step(delta, tasks, projs); if (!targetId) return false;
    const target = tasks.find(x => +x.id === targetId), tSlug = target ? canonicalProjectSlug(target.project, projs) : '', tKey = target && target.assignee !== 'owner' ? sessionGroupKey(target) : '';
    if (ui.route !== 'home' && target && ((tSlug !== ui.projectSlug) || (!isNamedProject(tSlug) && tKey && tKey !== ui.agentKey))) {
      scrolledTimelineKey = '';
      ui.projectSlug = tSlug; ui.agentKey = tKey; ui.agentRepId = targetId; ui.openSubId = ''; ui.taskLimit = 60; ui.route = 'agent'; ui.agentTab = 'tasks';
      if (isNamedProject(tSlug)) { const lead = deriveProjectLead(tSlug, st); ui.agentKey = lead.leadAgent?.key || tKey; ui.agentRepId = Number(lead.leadAgent?.rep?.id || targetId); ui.agentTaskFilter = loadSavedTaskFilter(`project:${tSlug}`, filterMem); }
      else if (tKey) ui.agentTaskFilter = loadSavedTaskFilter(`agent:${tKey}`, filterMem);
      rightPanel.syncProject(tSlug); if (ui.agentRepId) loadSessionData(ui.agentKey, ui.agentRepId, false);
    }
    openTaskOverlay(targetId, true); return true;
  };
  const closeTaskOverlay = () => { if (!ui.overlayTaskId) return; leaveTaskId(ui.overlayTaskId, 0); ui.overlayTaskId = 0; unreadNav.reset(); setHash(buildHash()); render(true); };
  const reviewUnread = () => {
    const st = deps.getState?.() || {};
    const tid = firstUnreadTaskId(st.tasks || [], st.projects || [], { preferredProjectSlug: ui.route === 'home' ? '' : (ui.projectSlug || getActiveProject()), preferredAgentKey: ui.route === 'agent' ? ui.agentKey : '' });
    if (tid) openTaskOverlay(tid);
    return Boolean(tid);
  };
  const focusComposer = () => {
    const sel = ui.overlayTaskId > 0 ? '#v5-task-canvas #v5-session-inp, #v5-session-inp' : (ui.route === 'home' ? '#v5-compose-inp' : '#v5-session-inp, #v5-lead-start-inp');
    const el = root?.querySelector?.(sel);
    if (el?.focus) { el.focus(); return true; }
    return false;
  };

  const openTask = id => {
    const num = +id || 0; if (!num) return;
    if (ui.route === 'task') {
      leaveTaskId(ui.taskId, num); const t = deps.byId().get(num); ui.taskId = num; ui.drawerOpen = false;
      if (t) { ui.projectSlug = canonicalProjectSlug(t.project, deps.getState()?.projects || []); if (t.assignee !== 'owner') { ui.agentKey = sessionGroupKey(t); ui.agentRepId = num; } }
      if (markedVisitTaskId === num) markedVisitTaskId = 0;
      setHash(buildHash()); markVisitReadIfNeeded(num); loadTask(num); return render(true);
    }
    openTaskOverlay(num);
  };

  const openSubagent = (idOrIdx, agentKey = ui.agentKey, repId = ui.agentRepId) => {
    const a = findAgent(agentKey, repId) || (activeTaskId() ? findAgent('', activeTaskId()) : null);
    const k = a?.key || agentKey, rid = Number(a?.rep?.id || repId || activeTaskId() || 0);
    if (!k) { rightPanel.setOpen(true, 'subagents'); return; }
    const subs = getMergedSubs(a);
    const s = typeof idOrIdx === 'number' ? subs[idOrIdx] : subs.find(x => matchSub(x, idOrIdx));
    const sid = s?.id || (typeof idOrIdx === 'string' ? idOrIdx : '');
    ui.openSubId = sid;
    if (sid) rightPanel.openSubagentTab(sid, cleanLabel(s?.name || 'Subagent'));
    else rightPanel.setOpen(true, 'subagents');
    if (sid) loadSubTranscript(k, rid, sid, s);
    setHash(buildHash());
    render(true);
  };

  const followUpTask = id => {
    const t = deps.byId?.().get(+id);
    if (!t) return;
    const inThisTask = (ui.overlayTaskId && +ui.overlayTaskId === +t.id) || (ui.route === 'task' && +ui.taskId === +t.id);
    const k = sessionGroupKey(t), dk = inThisTask ? taskDraftKey(t.id) : k, list = sessFollowUps.get(dk) || [];
    const exists = list.some(x => x.id === +t.id);
    if (exists) sessFollowUps.set(dk, list.filter(x => x.id !== +t.id));
    else { list.push({ id: +t.id, title: cleanLabel(t.title || 'Untitled task') }); sessFollowUps.set(dk, list); }
    if (ui.overlayTaskId && +ui.overlayTaskId === +t.id) render(true);
    else if (ui.route === 'task' && +ui.taskId === +t.id) render(true);
    else openAgent(k, t.id, 'tasks');
    if (!exists) setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
  };

  const quoteText = snippet => {
    const clean = String(snippet || '').trim();
    if (!clean || (ui.route !== 'task' && ui.route !== 'agent' && !ui.overlayTaskId)) return false;
    const dk = composerDraftKey(); if (!dk) return false;
    const list = sessQuotes.get(dk) || []; list.push(clean); sessQuotes.set(dk, list);
    invalidateComposerCache();
    render(true);
    setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
    return true;
  };

  const pickElement = picked => {
    if (!picked || typeof picked !== 'object') return false;
    if (ui.route !== 'task' && ui.route !== 'agent' && !ui.overlayTaskId) return false;
    const dk = composerDraftKey(); if (!dk) return false;
    const list = sessElements.get(dk) || []; list.push(picked); sessElements.set(dk, list);
    invalidateComposerCache();
    render(true);
    setTimeout(() => root?.querySelector('#v5-session-inp')?.focus?.(), 0);
    return true;
  };

  const startAttachmentUpload = item => {
    if (!item || item.path || item._uploadPromise || (typeof XMLHttpRequest !== 'function' && typeof FileReader !== 'function' && !item.file?.data)) return null;
    item.uploadState = 'uploading'; item.progress = typeof XMLHttpRequest === 'function' ? 0 : null; item.error = '';
    const refreshAtt = () => { invalidateComposerCache(); render(true); };
    item._uploadPromise = uploadAttachmentWithProgress(item, { api: deps.api, onProgress: pct => { if (item.uploadState === 'uploading') { item.progress = pct; refreshAtt(); } } })
      .then(path => { item.path = path; item.uploadState = 'done'; item.progress = 100; item._uploadPromise = null; refreshAtt(); return path; })
      .catch(err => { item._uploadPromise = null; if (err?.message === 'Upload cancelled') return ''; item.uploadState = 'error'; item.error = err?.message || 'Upload failed'; refreshAtt(); return ''; });
    return item._uploadPromise;
  };
  const resolveBatchAttachments = async batch => {
    const lines = [];
    for (const item of batch || []) {
      if (!item.path) {
        if (item._uploadPromise) await item._uploadPromise;
        else if (item.uploadState === 'error') await startAttachmentUpload(item);
        else { const txt = await uploadSessionFiles([item], deps.api); if (txt) { lines.push(txt); continue; } }
        if (!item.path) throw new Error(item.error || `Could not upload ${item.name || 'attachment'}`);
      }
      if (item.path) lines.push(`Attachment: ${item.path}`);
    }
    return lines.join('\n');
  };
  const addSessionFiles = (key, fileList) => {
    if (!key || !fileList?.length) return;
    const arr = sessFiles.get(key) || [], added = appendFilesToComposerList(arr, fileList, MAX_ATTACHMENT, file => { ui.toast = { title: 'File too large', detail: `${file.name}: attachments must be 25 MB or smaller.` }; });
    sessFiles.set(key, arr);
    for (const { idx } of added) if (arr[idx]) startAttachmentUpload(arr[idx]);
    const liveEd = liveEditorForKey(key);
    if (liveEd?.classList?.contains?.('v5-comp-editor') && added.length) {
      const target = key === '__home__' ? 'home' : (key.startsWith('__lead__:') ? 'lead' : 'session'), saved = savedCaretByKey.get(key) || null, built = buildComposerChips({ atts: arr, target, cleanLabel, esc });
      for (const { idx } of added) if (built[idx]) insertChipIntoEditor(liveEd, decorateAttChipHtml(built[idx].html, arr[idx], idx, target, esc), saved);
      savedCaretByKey.delete(key); invalidateComposerCache();
    }
    render(true);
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
      const warnText = Array.isArray(r?.warnings) && r.warnings.length ? r.warnings.join(' ') : '';
      const baseMsg = r?.message || r?.summary || 'Session is now running in Cloud.';
      const detail = warnText && !baseMsg.includes(warnText) ? `${baseMsg} ${warnText}` : baseMsg;
      ui.toast = { title: 'Transferred to Cloud', detail, taskId: Number(r?.task_id || r?.session_id || 0) };
      await deps.tick?.();
    } catch (e) { clearTimeout(stepTimer); ui.toast = { title: 'Transfer unavailable', detail: e.message || 'Could not transfer session.' }; }
    finally { ui.transferringTaskId = 0; ui.transferStatusText = ''; render(true); }
  };

  const doMarkAllRead = async (rawProj = '', rawAgentId = 0, isGlobal = false) => {
    const st = deps.getState?.() || {}, regProjs = st.projects || [], nowTs = Number(st.now || 0) || Date.now();
    const canonProj = isGlobal ? '' : canonicalProjectSlug(rawProj, regProjs), aid = isGlobal ? 0 : Number(rawAgentId || 0), activeA = isGlobal ? null : findAgent();
    const matchSet = new Set(activeA ? activeA.tasks.map(x => +x.id) : []), matchedIds = [];
    for (const t of st.tasks || []) {
      if (!t || t.status !== 'done' || t.assignee === 'owner' || !isPanelTaskUnread(t)) continue;
      const inScope = isGlobal ? true : (isNamedProject(canonProj) ? canonicalProjectSlug(t.project, regProjs) === canonProj : (aid > 0 ? Number(t.agent_id) === aid : (matchSet.size ? matchSet.has(+t.id) : true)));
      if (!inScope) continue;
      const rv = Math.max(Number(t.updated || 1), nowTs);
      t.reviewed_at = rv; t.checked_at = Math.max(Number(t.checked_at || 0), rv); t.unread_updates = 0;
      matchedIds.push(+t.id);
    }
    if (isGlobal) { for (const pm of regProjs) if (pm && pm.unread_done_count !== undefined) pm.unread_done_count = 0; }
    else if (isNamedProject(canonProj)) { const pm = regProjs.find(p => String(p?.slug || '').toLowerCase() === canonProj.toLowerCase()); if (pm && pm.unread_done_count !== undefined) pm.unread_done_count = 0; }
    deps.onMarkAllReadLocal?.(matchedIds, isGlobal ? '*' : canonProj, isGlobal, aid);
    render(true);
    const payload = isGlobal ? {} : { ...(canonProj ? { project: canonProj } : {}), ...(aid > 0 ? { agent_id: aid } : {}) };
    try { await deps.api('/api/tasks/mark-all-read', payload, 'POST', { idempotent: true }); await deps.tick?.(); }
    catch (err) { ui.toast = { title: 'Could not mark all read', detail: err?.message || 'Request failed' }; await deps.tick?.(); }
    render(true);
  };

  function bindRoot() {
    const syncDraftFromEditor = (ed, key) => {
      if (!ed || !key) return;
      sessDrafts.set(key, readInlineComposerText(ed));
      syncInlineEditorEmpty(ed);
    };
    const editorDraftKey = ed => {
      const assocTid = Number(ed?.closest?.('form')?.dataset?.v5AssocTask || 0);
      if (assocTid > 0) return taskDraftKey(assocTid);
      if (ed?.closest?.('[data-v5-bg-comp]')) return findAgent()?.key || '';
      return composerDraftKey();
    };
    const removeChipByInfo = (info, editorEl = null) => {
      if (!info) return;
      if (info.kind === 'file') {
        const k = mentionKeyForEditor(editorEl);
        if (k && info.path) sessMentions.set(k, (sessMentions.get(k) || []).filter(p => p !== info.path));
        if (editorEl && k) syncDraftFromEditor(editorEl, k);
      } else if (info.kind === 'att') {
        const k = attachKeyFor(info.target || 'session');
        if (k) { const arr = sessFiles.get(k) || []; arr[info.idx]?._xhr?.abort?.(); if (arr[info.idx]?.preview) URL.revokeObjectURL?.(arr[info.idx].preview); arr.splice(info.idx, 1); sessFiles.set(k, arr); if (editorEl) syncDraftFromEditor(editorEl, k); }
      } else {
        const dk = editorDraftKey(editorEl);
        if (!dk) return;
        if (info.kind === 'fu') sessFollowUps.set(dk, (sessFollowUps.get(dk) || []).filter(x => x.id !== info.id));
        else if (info.kind === 'q') { const arr = [...(sessQuotes.get(dk) || [])]; arr.splice(info.idx, 1); sessQuotes.set(dk, arr); }
        else if (info.kind === 'el') { const arr = [...(sessElements.get(dk) || [])]; arr.splice(info.idx, 1); sessElements.set(dk, arr); }
        if (editorEl) syncDraftFromEditor(editorEl, dk);
      }
      invalidateComposerCache();
    };
    const setAttachFrom = e => {
      const lbl = e.target?.closest?.('[data-v5-attach]');
      if (lbl) {
        activeAttachTarget = lbl.dataset.v5Attach || 'session';
        const k = attachKeyFor(activeAttachTarget), ed = liveEditorForKey(k);
        if (ed) { const c = saveEditorCaret(ed); if (c) savedCaretByKey.set(k, c); }
        ensureFilePicker();
      }
    };
    root.addEventListener('pointerdown', setAttachFrom, { passive: true });
    const onHoverPrefetch = e => { const r = e.target?.closest?.('[data-v5-task-row],[data-v5-task]'); const id = +(r?.dataset?.v5TaskRow || r?.dataset?.v5Task || 0); if (id) prefetch([deps.byId?.().get(id) || id]); };
    root.addEventListener('pointerenter', onHoverPrefetch, true); root.addEventListener('focusin', onHoverPrefetch);
    root.addEventListener('auxclick', e => { rightPanel.handleAuxClick(e); });
    root.addEventListener('keydown', e => {
      if (e.target?.id === 'v5-qopen-inp') {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); ui.quickOpen = false; return render(true); }
        const { filterQuery } = splitQuickOpenQuery(ui.quickOpenQuery), hits = fuzzyFilterFiles(getQuickOpenFiles(), filterQuery, 16);
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); if (hits.length) { ui.quickOpenIdx = (ui.quickOpenIdx + (e.key === 'ArrowDown' ? 1 : -1) + hits.length) % hits.length; render(true); } return; }
        if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); pickQuickOpen(ui.quickOpenIdx); return; }
        return;
      }
      if (mentionMenu.handleKeydown(e)) return;
      if (isTouchMobileDevice() && e.key === 'Enter' && !e.isComposing && e.keyCode !== 229 && isComposerInputEl(e.target)) {
        const ed = e.target; if (typeof queueMicrotask === 'function') queueMicrotask(() => { const dk = mentionKeyForEditor(ed); if (dk) syncDraftFromEditor(ed, dk); ed.scrollIntoView?.({ block: 'nearest' }); });
        return;
      }
      if (handleInlineComposerKeydown(e, {
        onRemoveChip: (info, ed) => { removeChipByInfo(info, ed); render(true); },
        onRestoreMeta: (m, ed) => { const dk = ed.id === 'v5-compose-inp' ? '__home__' : (ed.id === 'v5-lead-start-inp' ? `__lead__:${ed.closest?.('form')?.dataset?.v5ProjSlug ?? ui.projectSlug ?? ''}` : editorDraftKey(ed)); if (!dk || !m) return; if (m.atts) sessFiles.set(dk, m.atts.map(it => ({ ...it, preview: it.isImage && it.file && typeof URL?.createObjectURL === 'function' ? URL.createObjectURL(it.file) : it.preview }))); if (m.fus) sessFollowUps.set(dk, [...m.fus]); if (m.qs) sessQuotes.set(dk, [...m.qs]); if (m.els) sessElements.set(dk, [...m.els]); },
      })) return;
      if (e.key !== 'Enter' && e.key !== ' ') return;
      const lbl = e.target?.closest?.('[data-v5-attach]');
      if (lbl) { e.preventDefault(); activeAttachTarget = lbl.dataset.v5Attach || 'session'; ensureFilePicker()?.click(); }
    });
    root.addEventListener('contextmenu', e => {
      const taskRow = e.target?.closest?.('[data-v5-task-row]');
      if (taskRow && taskRow.dataset?.v5TaskDone === '1') {
        e.preventDefault();
        const tid = Number(taskRow.dataset.v5TaskRow || 0);
        if (!tid) return;
        const vw = globalThis.innerWidth || 1280, vh = globalThis.innerHeight || 800;
        const x = Math.min(Math.max(8, e.clientX || 16), Math.max(8, vw - 220));
        const y = Math.min(Math.max(8, e.clientY || 16), Math.max(8, vh - 120));
        ui.ctxMenu = { x, y, kind: 'task', taskId: tid, unread: taskRow.dataset.v5TaskUnread === '1' };
        return render(true);
      }
      const btn = e.target?.closest?.('#v5-rail .v5-rbtn[data-v5-proj], #v5-rail .v5-rbtn[data-v5-session]');
      if (!btn) return;
      e.preventDefault();
      const st = deps.getState?.() || {};
      const vw = globalThis.innerWidth || 1280, vh = globalThis.innerHeight || 800;
      const x = Math.min(Math.max(8, e.clientX || 16), Math.max(8, vw - 248));
      const y = Math.min(Math.max(8, e.clientY || 16), Math.max(8, vh - 310));
      if (btn.dataset.v5Proj !== undefined) {
        const sl = btn.dataset.v5Proj, lead = deriveProjectLead(sl, st);
        const pSum = deriveProjects(st).find(p => p.slug === sl);
        const rep = lead.leadAgent?.rep || pSum?.rep || null;
        const rootT = lead.leadAgent?.rootTask || rep;
        ui.ctxMenu = { x, y, kind: 'project', slug: sl, taskId: Number(rep?.id || 0), rootTaskId: Number(rootT?.id || rep?.id || 0), title: lead.label || projectDisplayLabel(sl), status: rep?.status || '', pinned: Boolean(rep?.pinned), hasFolder: true, path: pSum?.path || pSum?.vmPath || '', unreadDone: Number(pSum?.unreadDone || 0) };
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
      const opt = e.target.closest('#inline-decision [data-option]');
      if (opt && curTid) {
        e.stopPropagation();
        const idx = +opt.dataset.option;
        if (selectedClarifyOpt.get(curTid) === idx) selectedClarifyOpt.delete(curTid);
        else selectedClarifyOpt.set(curTid, idx);
        invalidateComposerCache();
        return render(true);
      }
      const subCard = e.target.closest('.sub-live-card');
      if (subCard && curTid && !e.target.closest('[data-v5-open-sub]')) {
        e.stopPropagation();
        const cardRef = subCard.dataset?.v5SubCard || '', nm = subCard.querySelector('strong')?.textContent?.trim() || '', t = deps.byId?.().get(curTid);
        if (t) {
          const k = sessionGroupKey(t), a = findAgent(k, t.id), subs = getMergedSubs(a);
          const hit = (cardRef && subs.find(s => matchSub(s, cardRef))) || subs.find(s => String(s.name || '').trim().toLowerCase() === nm.toLowerCase()) || subs.find(isSubWorking) || subs[0];
          return openSubagent(hit ? hit.id : (cardRef || nm), k, t.id);
        }
      }
      const b = e.target.closest('[data-v5-qopen-open],[data-v5-qopen-close],[data-v5-qopen-pick],[data-v5-outbox-retry],[data-v5-outbox-drop],[data-v5-file-rm],[data-v5-ctx-close],[data-v5-ctx-act],[data-v5-task-menu],[data-v5-runtime-menu],[data-v5-toggle-read],[data-v5-thread-toggle],[data-v5-trace-toggle],[data-v5-step-toggle],[data-v5-reply-toggle],[data-v5-tl-more],[data-v5-tl-img],[data-v5-tl-sender-proj],[data-v5-tl-sender-task],[data-v5-choices-rm],[data-v5-railtab],[data-v5-session],[data-v5-el-rm],[data-v5-unread-prev],[data-v5-unread-next],[data-v5-review-unread],[data-v5-close-task-overlay],[data-v5-route],[data-v5-alwayson],[data-v5-run-consolidation],[data-v5-toggle-index-life],[data-v5-run-index-sync],[data-v5-orch-refresh],[data-v5-proj],[data-v5-view],[data-v5-agent],[data-v5-agent-task],[data-v5-task],[data-v5-task-row],[data-v5-apr],[data-v5-pfilt],[data-v5-atfilt],[data-v5-mark-all-read],[data-v5-more-review],[data-v5-more-tasks],[data-v5-open-sub],[data-v5-open-sub-agent],[data-v5-sub-id],[data-v5-sub-back],[data-v5-sub-refresh],[data-v5-sub-retry],[data-v5-sub-dismiss],[data-v5-sub-resume-all],[data-v5-sub-dismiss-all],[data-v5-attach],[data-v5-att-preview],[data-v5-att-retry],[data-v5-att-rm],[data-v5-fu-rm],[data-v5-q-rm],[data-v5-task-resume],[data-v5-atab],[data-v5-vlens],[data-v5-exp],[data-v5-install],[data-v5-transfer],[data-v5-owner-done],[data-v5-drawer],[data-v5-cmd],[data-v5-settings],[data-v5-close-modal],[data-v5-quiet],[data-v5-add-obj],[data-v5-toast-close],[data-v5-copy-toast]'); if (!b) { if (ui.ctxMenu) { ui.ctxMenu = null; render(true); } return; }
      const d = b.dataset;
      if (d.v5OutboxRetry) { e.stopPropagation(); return outboxCtl.flush(); }
      if (d.v5OutboxDrop) { e.stopPropagation(); outboxCtl.discard(d.v5OutboxDrop, dropOptimistic); invalidateComposerCache(); return render(true); }
      if (d.v5QopenOpen) { e.stopPropagation(); return openQuickOpen(); }
      if (d.v5QopenClose) { if (d.v5QopenClose === 'backdrop' && e.target !== b) return; ui.quickOpen = false; return render(true); }
      if (d.v5QopenPick !== undefined) { e.stopPropagation(); pickQuickOpen(+d.v5QopenPick); return; }
      if (d.v5TaskMenu) { e.stopPropagation(); const r = b.getBoundingClientRect?.() || { right: 240, bottom: 120 }, vw = globalThis.innerWidth || 1280, vh = globalThis.innerHeight || 800; ui.ctxMenu = { x: Math.min(Math.max(8, (r.right || 240) - 200), Math.max(8, vw - 220)), y: Math.min(Math.max(8, (r.bottom || 120) + 4), Math.max(8, vh - 120)), kind: 'task', taskId: +d.v5TaskMenu, unread: d.v5TaskUnread === '1' }; return render(true); }
      if (d.v5RuntimeMenu) { e.stopPropagation(); const r = b.getBoundingClientRect?.() || { left: 260, bottom: 52 }, vw = globalThis.innerWidth || 1280, vh = globalThis.innerHeight || 800, a = findAgent(), rep = a?.rep || deps.byId?.().get(+d.v5RuntimeTask), tx = sessionTransferMeta(rep); ui.ctxMenu = { x: Math.min(Math.max(8, r.left || 260), Math.max(8, vw - 248)), y: Math.min(Math.max(8, (r.bottom || 52) + 4), Math.max(8, vh - 160)), kind: 'runtime', taskId: Number(rep?.id || d.v5RuntimeTask || 0), transferId: Number(tx?.id || 0), runtimeLabel: b.title || b.textContent || '' }; return render(true); }
      if (d.v5ToggleRead) { e.stopPropagation(); const tid = +d.v5ToggleRead || 0; if (tid) { if (typeof globalThis.toggleKeepUnreadTask === 'function') globalThis.toggleKeepUnreadTask(tid); else { const t = deps.byId?.().get(tid) || (deps.getState?.()?.tasks || []).find(x => +x.id === tid); if (t) { const nxt = !isTaskUnreadDone(t); t.reviewed_at = nxt ? 0 : Math.max(Number(t.updated || 1), Date.now()); if (!nxt) t.unread_updates = 0; deps.api?.(`/api/tasks/${tid}/reviewed`, { reviewed: !nxt }, 'POST')?.catch?.(() => {}); } } } return render(true); }
      if (d.v5ThreadToggle) { e.stopPropagation(); const rk = +d.v5ThreadToggle || 0; if (rk) { const isExp = b.getAttribute?.('aria-expanded') === 'true'; if (isExp) { expandedThreads.delete(rk); collapsedThreads.add(rk); } else { collapsedThreads.delete(rk); expandedThreads.add(rk); } } return render(true); }
      if (d.v5TraceToggle) { e.stopPropagation(); const pid = String(d.v5TraceToggle || '').trim(); if (pid) { if (expandedTraces.has(pid)) expandedTraces.delete(pid); else { expandedTraces.add(pid); if (!traceCache.has(pid)) return loadPromptTrace(pid); } } return render(true); }
      if (d.v5StepToggle) { e.stopPropagation(); const sk = String(d.v5StepToggle || '').trim(); if (sk) { if (expandedSteps.has(sk)) expandedSteps.delete(sk); else expandedSteps.add(sk); } return render(true); }
      if (d.v5ReplyToggle) { e.stopPropagation(); const rid = String(d.v5ReplyToggle || '').trim(); if (rid) { if (expandedReplies.has(rid)) expandedReplies.delete(rid); else expandedReplies.add(rid); } return render(true); }
      if (d.v5TlMore) { e.stopPropagation(); const sk = filterScopeKey(), curTl = timelineByScope.get(sk), a = findAgent(); if (curTl?.next_before_at > 0) loadPromptTimeline(sk, { slug: ui.projectSlug, repId: a?.rep?.id || ui.agentRepId, force: true, beforeAt: curTl.next_before_at }); return render(true); }
      if (d.v5TlImg) { e.preventDefault(); e.stopPropagation(); deps.openLightbox?.(d.v5TlImg, d.v5TlImgName || 'Image'); return; }
      if (d.v5TlSenderProj !== undefined || d.v5TlSenderTask !== undefined) { e.stopPropagation(); const stid = Number(d.v5TlSenderTask || 0), sproj = String(d.v5TlSenderProj || '').trim(); if (stid > 0) return openAgentForTask(stid); if (sproj) return openProject(sproj); return; }
      if (d.v5ChoicesRm) {
        e.stopPropagation();
        if (curTid) {
          selectedClarifyOpt.delete(curTid);
          const curT = deps.byId?.().get(curTid);
          const cid = String(curT?.clarify?.id || '');
          setStructuredDetached(curTid, cid, true);
          invalidateComposerCache();
        }
        return render(true);
      }
      if (d.v5CtxClose) { ui.ctxMenu = null; return render(true); }
      if (d.v5CtxAct) {
        const ctx = ui.ctxMenu; ui.ctxMenu = null; render(true);
        if (!ctx) return;
        if (d.v5CtxAct === 'toggle-task-read' && ctx.taskId) { globalThis.toggleKeepUnreadTask?.(ctx.taskId); return render(true); }
        if (d.v5CtxAct === 'transfer-hive' && ctx.taskId) return doTransfer(ctx.taskId, 'hive');
        if (d.v5CtxAct === 'mark-all-read' && ctx.slug) return doMarkAllRead(ctx.slug, 0);
        if (d.v5CtxAct === 'open-project' && ctx.slug) return openProject(ctx.slug);
        if (d.v5CtxAct === 'copy-path' && ctx.path) {
          try { await navigator.clipboard?.writeText?.(ctx.path); } catch {}
          ui.toast = { title: 'Copied folder path', detail: ctx.path };
          return render(true);
        }
        if (d.v5CtxAct === 'archive-project' && ctx.slug) {
          if (ctx.taskId && typeof globalThis.confirm === 'function' && !globalThis.confirm(`Archive project "${ctx.title || ctx.slug}"?`)) return;
          try {
            await deps.api(`/api/projects/${encodeURIComponent(ctx.slug)}/archive`, { slug: ctx.slug });
            if (ui.projectSlug && ui.projectSlug.toLowerCase() === ctx.slug.toLowerCase()) {
              leaveCurrentTask();
              ui.route = 'home'; ui.projectSlug = ''; ui.agentKey = ''; ui.agentRepId = 0; ui.taskLimit = 60;
              setHash(buildHash());
            }
            await deps.tick?.();
          } catch (err) { ui.toast = { title: 'Could not archive project', detail: err?.message || 'Request failed' }; }
          return render(true);
        }
        if (!ctx.taskId) return;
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
            const t = deps.byId?.().get(ctx.taskId) || (deps.getState?.()?.tasks || []).find(x => +x.id === +ctx.taskId);
            if (d.v5CtxAct === 'handoff-vm' && isExtTask(t)) return doTransfer(ctx.taskId, 'hive');
            const target = d.v5CtxAct === 'handoff-mac' ? 'mac' : 'vm';
            if (target === 'vm') { ui.toast = { title: 'Handing off to Cloud VM…', detail: 'Syncing workspace to Cloud VM.' }; render(true); }
            const r = await deps.api(`/api/tasks/${ctx.taskId}/handoff-node`, { target });
            const warnText = Array.isArray(r?.warnings) && r.warnings.length ? r.warnings.join(' ') : '';
            const baseNote = r?.note || 'Updated execution node.';
            ui.toast = { title: target === 'mac' ? 'Switched to Local Mac' : 'Handed off to Cloud VM', detail: warnText && !baseNote.includes(warnText) ? `${baseNote} ${warnText}` : baseNote };
            await deps.tick?.();
          }
          else if (d.v5CtxAct === 'retire') await deps.retireTask?.(ctx.taskId);
        } catch (err) { ui.toast = { title: 'Action failed', detail: err?.message || 'Request failed' }; }
        return render(true);
      }
      if (ui.ctxMenu) ui.ctxMenu = null;
      if (d.v5Railtab) { ui.railTab = d.v5Railtab === 'sessions' ? 'sessions' : 'projects'; ui.showQuiet = false; return render(true); }
      if (d.v5Session) return openAgent(d.v5Session, +d.v5SessionTask || 0);
      const rmChipClick = info => {
        const chipEl = b.closest?.('[data-v5-chip-kind]'), ed = b.closest?.('.v5-comp-editor');
        if (chipEl) removeChipNodeFromEditor(ed, chipEl);
        removeChipByInfo(info, ed);
        return render(true);
      };
      if (d.v5FileRm !== undefined) return rmChipClick({ kind: 'file', path: d.v5FileRm });
      if (d.v5ElRm !== undefined) return rmChipClick({ kind: 'el', idx: +d.v5ElRm });
      if (d.v5UnreadPrev || d.v5UnreadNext) { e.preventDefault(); e.stopPropagation(); return stepUnread(d.v5UnreadPrev ? -1 : 1); }
      if (d.v5ReviewUnread) { e.preventDefault(); e.stopPropagation(); return reviewUnread(); }
      if (d.v5CloseTaskOverlay) { if (d.v5CloseTaskOverlay === 'backdrop' && e.target !== b) return; e.preventDefault(); e.stopPropagation(); return closeTaskOverlay(); }
      if (d.v5Install) { e.stopPropagation(); b.disabled = true; b.textContent = 'Installing…'; try { await deps.api('/api/addons/install', { slug: d.v5Install }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Install failed', detail: err.message }; } return render(true); }
      if (d.v5Route) { leaveCurrentTask(); ui.route = d.v5Route; ui.taskLimit = 60; ui.drawerOpen = false; setHash(buildHash()); if (ui.route === 'addons') loadMarket(); }
      else if (d.v5Alwayson) { leaveCurrentTask(); ui.route = 'alwayson_agent'; ui.alwaysOnId = d.v5Alwayson; ui.drawerOpen = false; setHash(buildHash()); if (ui.alwaysOnId === 'orchestrator') loadOrchestratorLogs(); }
      else if (d.v5OrchRefresh) { loadOrchestratorLogs(); return; }
      else if (d.v5RunConsolidation) { b.disabled = true; b.textContent = 'Running…'; try { await deps.api('/api/knowledge/consolidate', {}); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Consolidation failed', detail: err.message }; } return render(true); }
      else if (d.v5ToggleIndexLife !== undefined) { try { await deps.api('/api/index-life/config', { enabled: d.v5ToggleIndexLife === '1' }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Update failed', detail: err.message }; } return render(true); }
      else if (d.v5RunIndexSync) { b.disabled = true; b.textContent = 'Starting…'; try { await deps.api('/api/sessions', { title: 'Index My Life', node: 'dashboard', personal_audit: { mode: 'sync', continuous: true } }); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Sync failed', detail: err.message }; } return render(true); }
      else if (d.v5Proj !== undefined) return openProject(d.v5Proj);
      else if (d.v5View === 'knowledge') { ui.settingsOpen = true; ui.drawerOpen = false; globalThis.__hiveV5SettingsTab?.('knowledge'); deps.ensureSettingsData?.(); return render(true); }
      else if (d.v5View) { leaveCurrentTask(); ui.route = 'view'; ui.viewId = d.v5View; ui.viewQuery = ''; ui.expKey = ''; ui.drawerOpen = false; setHash(buildHash()); }
      else if (d.v5Agent) return openAgent(d.v5Agent, +d.v5AgentTask || 0);
      else if (d.v5AgentTask) return openAgentForTask(+d.v5AgentTask);
      else if (d.v5Task || d.v5TaskRow) return openTask(d.v5Task || d.v5TaskRow);
      else if (d.v5Apr) ui.openAprId = ui.openAprId === d.v5Apr ? '' : d.v5Apr;
      else if (d.v5Pfilt) { ui.projFilter = effectiveTaskFilter(d.v5Pfilt); saveTaskFilter(`project:${ui.projectSlug || 'general'}`, ui.projFilter, filterMem); ui.taskLimit = 60; prefetch(collectPrefetchTaskIds(findAgent()?.tasks || [], 8)); }
      else if (d.v5Atfilt) { scrolledTimelineKey = ''; ui.agentTaskFilter = effectiveTaskFilter(d.v5Atfilt); saveTaskFilter(filterScopeKey(), ui.agentTaskFilter, filterMem); ui.taskLimit = 60; const a = findAgent(); prefetch(collectPrefetchTaskIds(a?.tasks || [], 8)); if (ui.agentTaskFilter === 'prompts') loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: a?.rep?.id || ui.agentRepId, force: false }); else { const sc = root?.querySelector?.('.v5-agent-scroll'); if (sc) sc.scrollTop = 0; } }
      else if (d.v5MarkAllRead) return doMarkAllRead(d.v5MarProj || '', +d.v5MarAgent || 0, d.v5MarkAllRead === 'all');
      else if (d.v5MoreReview) ui.showAllReview = !ui.showAllReview;
      else if (d.v5MoreTasks) ui.taskLimit = (Number(ui.taskLimit) || 60) + 60;
      else if (d.v5OpenSub) return openSubagent(d.v5OpenSub);
      else if (d.v5OpenSubAgent) { openAgent(d.v5OpenSubAgent, +d.v5OpenSubTask || 0, 'tasks', d.v5OpenSubId || ''); if (!d.v5OpenSubId) rightPanel.setOpen(true, 'subagents'); return; }
      else if (d.v5SubId) return openSubagent(d.v5SubId);
      else if (d.v5SubBack) { ui.openSubId = ''; rightPanel.addTab({ kind: 'subagents' }); setHash(buildHash()); }
      else if (d.v5SubRefresh) { const a = findAgent(); if (a && ui.openSubId) return loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(x => matchSub(x, ui.openSubId))); }
      else if (d.v5SubResumeAll || d.v5SubDismissAll) {
        e.stopPropagation();
        const isResume = Boolean(d.v5SubResumeAll), a = findAgent(), repId = Number(a?.rep?.id || 0);
        const paused = getMergedSubs(a).filter(s => s && (s.status === 'needs' || isSubError(s)) && Number(s.task_id) > 0);
        if (repId) {
          b.disabled = true;
          try {
            try { await deps.api(`/api/tasks/${repId}/subagents/${isResume ? 'resume-paused' : 'dismiss-paused'}`, {}); }
            catch (bulkErr) {
              if (!isResume || !paused.length) throw bulkErr;
              for (const sub of paused) await deps.api(`/api/tasks/${sub.task_id}/resume`, {});
            }
            ui.toast = { title: isResume ? 'Resumed paused subagents' : 'Dismissed paused subagents', detail: paused.length ? `${paused.length} ${paused.length === 1 ? 'subagent' : 'subagents'} updated.` : '' };
            await deps.tick?.();
            if (a) loadSessionData(a.key, a.rep.id, true);
          } catch (err) { ui.toast = { title: isResume ? 'Could not resume subagents' : 'Could not dismiss subagents', detail: err?.message || 'Request failed' }; }
          finally { if (b) b.disabled = false; }
        }
      }
      else if (d.v5SubRetry || d.v5SubDismiss) {
        e.stopPropagation();
        const isRetry = Boolean(d.v5SubRetry), subTid = Number(d.v5SubRetry || d.v5SubDismiss || 0);
        if (subTid) {
          b.disabled = true;
          try {
            const res = await deps.api(`/api/tasks/${subTid}/${isRetry ? 'resume' : 'drop'}`, isRetry ? { retry: true } : {});
            if (isRetry && res?.switched && res?.model) {
              ui.toast = { title: 'Resumed subagent', detail: `Switched to ${res.model}` };
            }
            if (!isRetry && ui.openSubId) { ui.openSubId = ''; setHash(buildHash()); }
            await deps.tick?.();
            const a = findAgent();
            if (a) { loadSessionData(a.key, a.rep.id, true); if (isRetry && ui.openSubId) loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(x => matchSub(x, ui.openSubId))); }
          } catch (err) { ui.toast = { title: isRetry ? 'Could not retry subagent' : 'Could not dismiss subagent', detail: err?.message || 'Request failed' }; }
          finally { if (b) b.disabled = false; }
        }
      }
      else if (d.v5TaskResume) { await deps.resumeTask?.(+d.v5TaskResume); return render(true); }
      else if (d.v5Attach) { activeAttachTarget = d.v5Attach || 'session'; ensureFilePicker(); return; }
      else if (d.v5AttPreview !== undefined) { const k = attachKeyFor(d.v5AttTarget || 'session'), item = k ? (sessFiles.get(k) || [])[+d.v5AttPreview] : null; if (item?.preview) deps.openLightbox?.(item.preview, item.name || 'Image'); return; }
      else if (d.v5AttRetry !== undefined) { e.stopPropagation(); const k = attachKeyFor(d.v5AttTarget || 'session'), item = k ? (sessFiles.get(k) || [])[+d.v5AttRetry] : null; if (item) { startAttachmentUpload(item); render(true); } return; }
      else if (d.v5AttRm !== undefined) return rmChipClick({ kind: 'att', idx: +d.v5AttRm, target: d.v5AttTarget || 'session' });
      else if (d.v5FuRm !== undefined) return rmChipClick({ kind: 'fu', id: +d.v5FuRm });
      else if (d.v5QRm !== undefined) return rmChipClick({ kind: 'q', idx: +d.v5QRm });
      else if (d.v5Atab) { ui.addonsTab = d.v5Atab; if (ui.addonsTab === 'marketplace') loadMarket(); }
      else if (d.v5Vlens) ui.viewLens = d.v5Vlens;
      else if (d.v5Exp) { if (e.target.closest('a')) return; ui.expKey = ui.expKey === d.v5Exp ? '' : d.v5Exp; }
      else if (d.v5Transfer) return doTransfer(d.v5Transfer, d.v5Target);
      else if (d.v5OwnerDone) { e.stopPropagation(); const oid = +d.v5OwnerDone; try { await deps.api(`/api/tasks/${oid}/complete`, {}); if (ui.overlayTaskId === oid) closeTaskOverlay(); await deps.tick?.(); } catch (err) { ui.toast = { title: 'Could not complete', detail: err.message }; } }
      else if (d.v5Drawer !== undefined) ui.drawerOpen = d.v5Drawer === '1' ? !ui.drawerOpen : false;
      else if (d.v5Cmd) return deps.openSearch?.();
      else if (d.v5Settings) { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); }
      else if (d.v5CloseModal) { if (d.v5CloseModal === 'backdrop' && e.target !== b) return; ui.settingsOpen = false; }
      else if (d.v5Quiet) ui.showQuiet = !ui.showQuiet;
      else if (d.v5AddObj) { ui.addingObj = !ui.addingObj; render(true); return root.querySelector('#v5-add-obj-inp')?.focus(); }
      else if (d.v5ToastClose) ui.toast = null;
      else if (d.v5CopyToast) { navigator.clipboard?.writeText(ui.toast?.cmd || '').then(() => { b.textContent = 'Copied'; setTimeout(() => { if (b.isConnected) b.textContent = 'Copy command'; }, 1400); }); return; }
      render(true);
    });
    const currentDropKey = () => {
      if (ui.overlayTaskId || ui.route === 'task') return composerDraftKey();
      if (ui.route === 'agent') return findAgent()?.key || (ui.projectSlug ? `__lead__:${ui.projectSlug}` : '');
      if (ui.route === 'project') return `__lead__:${ui.projectSlug || ''}`;
      if (ui.route === 'home') return '__home__';
      return '';
    };
    root.addEventListener('paste', e => {
      const k = currentDropKey(); if (!k) return;
      const cd = e.clipboardData;
      const files = cd?.files?.length ? [...cd.files] : [...(cd?.items || [])].filter(i => i.kind === 'file').map(i => i.getAsFile?.()).filter(Boolean);
      if (files.length) { e.preventDefault(); addSessionFiles(k, files); return; }
      const ed = e.target?.closest?.('.v5-comp-editor');
      if (ed && cd?.getData) {
        const plain = cd.getData('text/plain');
        if (plain) { e.preventDefault(); insertPlainTextIntoEditor(ed, plain); syncDraftFromEditor(ed, ed.id === 'v5-compose-inp' ? '__home__' : (ed.id === 'v5-lead-start-inp' ? `__lead__:${ed.closest?.('form')?.dataset?.v5ProjSlug ?? ui.projectSlug ?? ''}` : editorDraftKey(ed))); }
      }
    });
    root.addEventListener('dragover', e => { if (currentDropKey() && Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; } });
    root.addEventListener('drop', e => {
      const k = currentDropKey();
      if (!k || !e.dataTransfer?.files?.length) return;
      e.preventDefault(); addSessionFiles(k, [...e.dataTransfer.files]);
    });
    root.addEventListener('pointerdown', e => {
      if (e.target?.closest?.('[data-v5-rp-resizer]')) rightPanel.startResize(e);
    });
    root.addEventListener('input', e => {
      if (rightPanel.handleInput(e)) return;
      if (e.target.id === 'v5-qopen-inp') { ui.quickOpenQuery = e.target.value; ui.quickOpenIdx = 0; render(true); }
      else if (e.target.id === 'v5-proj-q') { ui.projQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-view-q') { ui.viewQuery = e.target.value; render(true); }
      else if (e.target.id === 'v5-session-inp' || e.target.id === 'v5-compose-inp' || e.target.id === 'v5-lead-start-inp') {
        const dk = mentionKeyForEditor(e.target);
        if (dk) syncDraftFromEditor(e.target, dk);
        if (isNamedProject(getActiveProject()) && !rightPanel.getProjectFiles().length && readInlineComposerText(e.target).includes('@')) rightPanel.ensureProjectFiles();
        mentionMenu.update(e.target);
      }
    });
    const collectMentions = (form, key) => [...new Set([...readInlineFileMentions(form?.querySelector?.('.v5-comp-editor')), ...(sessMentions.get(key) || [])])];
    const prependMentions = (text, paths) => { const miss = (paths || []).filter(p => p && !text.includes(`@${p}`)).map(p => `@${p}`); return miss.length ? [miss.join(' '), text].filter(Boolean).join(' ') : text; };
    root.addEventListener('submit', async e => {
      if (rightPanel.handleSubmit(e)) return;
      mentionMenu.close();
      e.preventDefault(); const fid = e.target.id, val = getComposerFieldValue(e.target).trim(), inp = e.target.querySelector?.('input[type=text],input:not([type=file]),textarea');
      const activePicker = () => filePicker || (typeof document !== 'undefined' ? document.getElementById?.('v5-file-picker') : null);
      try {
        if (fid === 'v5-home-composer') {
          const batch = [...(sessFiles.get('__home__') || [])], mPaths = collectMentions(e.target, '__home__'), fullVal = prependMentions(val, mPaths);
          if (!fullVal && !batch.length) return;
          clearLiveComposer(e.target, activePicker(), { atts: batch });
          sessDrafts.set('__home__', ''); sessFiles.set('__home__', []); sessMentions.set('__home__', []); invalidateComposerCache(); render(true);
          let payload = null;
          try {
            const attText = batch.length ? await resolveBatchAttachments(batch) : '', body = [fullVal, attText].filter(Boolean).join('\n\n'), cid = makeClientMsgId();
            payload = { prompt: body, client_msg_id: cid, node: typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? 'mobile' : 'dashboard' };
            const s = await deps.api('/api/sessions', payload, 'POST', { idempotent: true });
            revokeComposerPreviews(batch); await deps.tick?.();
            if (s?.id) { openAgentForTask(s.id); ui.agentTaskFilter = 'in_progress'; saveTaskFilter(filterScopeKey(), 'in_progress', filterMem); return render(true); }
          } catch (err) { if (payload && isTransientOutboxError(err)) outboxCtl.enqueuePrompt({ id: payload.client_msg_id, client_msg_id: payload.client_msg_id, scopeKey: '__home__', target: 'home', endpoint: '/api/sessions', payload, text: payload.prompt, at: Date.now() }); else { sessDrafts.set('__home__', val); sessFiles.set('__home__', batch); sessMentions.set('__home__', mPaths); invalidateComposerCache(); ui.toast = { title: 'Could not upload photo', detail: err.message }; } }
        }
        else if (fid === 'v5-lead-start-composer') {
          const projSlug = String(e.target.dataset?.v5ProjSlug ?? ui.projectSlug ?? '').trim(), lk = `__lead__:${projSlug}`, batch = [...(sessFiles.get(lk) || [])], mPaths = collectMentions(e.target, lk), fullVal = prependMentions(val, mPaths);
          if (!fullVal && !batch.length) return;
          const cid = makeClientMsgId(), optScope = isNamedProject(projSlug) ? `project:${projSlug}` : filterScopeKey(), optId = pushOptimistic(optScope, fullVal, batch, cid);
          clearLiveComposer(e.target, activePicker(), { atts: batch });
          sessDrafts.set(lk, ''); sessFiles.set(lk, []); sessMentions.set(lk, []); invalidateComposerCache(); render(true); scrollTimelineToLatest(true);
          let payload = null;
          try {
            const attText = batch.length ? await resolveBatchAttachments(batch) : '', body = [fullVal, attText].filter(Boolean).join('\n\n');
            payload = { prompt: body, client_msg_id: cid, ...(projSlug ? { project: projSlug } : {}), node: typeof navigator !== 'undefined' && /iPhone|iPad|Android/i.test(navigator.userAgent || '') ? 'mobile' : 'dashboard' };
            const s = await deps.api('/api/sessions', payload, 'POST', { idempotent: true });
            await deps.tick?.();
            if (isNamedProject(projSlug)) { openProject(projSlug); loadPromptTimeline(`project:${projSlug}`, { slug: projSlug, repId: ui.agentRepId || Number(s?.id || 0), force: true }); return; }
            if (s?.id) { dropOptimistic(optScope, optId, true); openAgentForTask(s.id); ui.agentTaskFilter = 'in_progress'; saveTaskFilter(filterScopeKey(), 'in_progress', filterMem); return render(true); }
          } catch (err) { if (payload && isTransientOutboxError(err)) outboxCtl.enqueuePrompt({ id: cid, client_msg_id: cid, scopeKey: optScope, target: 'lead', projectSlug: projSlug, endpoint: '/api/sessions', payload, text: fullVal, at: Date.now() }, optId); else { dropOptimistic(optScope, optId, false); sessDrafts.set(lk, val); sessFiles.set(lk, batch); sessMentions.set(lk, mPaths); invalidateComposerCache(); ui.toast = { title: 'Could not upload photo', detail: err.message }; } }
        }
        else if (fid === 'v5-session-composer') {
          const a = findAgent(); if (!a) return;
          const dk = composerDraftKey(a);
          const batch = [...(sessFiles.get(dk) || [])], fus = [...(sessFollowUps.get(dk) || [])], qs = [...(sessQuotes.get(dk) || [])], els = [...(sessElements.get(dk) || [])], mPaths = collectMentions(e.target, dk), fullVal = prependMentions(val, mPaths);
          const curTid = activeTaskId();
          const curTaskObj = curTid ? (deps.byId?.().get(curTid) || (deps.getState?.()?.tasks || []).find(x => +x.id === curTid)) : null;
          const activeSrClarify = curTaskObj && curTaskObj.status === 'needs' && !curTaskObj.has_pending_approval && !isNeedsError(curTaskObj) && hasStructuredReviewFields(curTaskObj.clarify) ? curTaskObj.clarify : null;
          const srSummary = activeSrClarify ? getStructuredSelectionSummary(curTid, activeSrClarify) : null;
          const pickedOptIdx = curTid && selectedClarifyOpt.has(curTid) ? selectedClarifyOpt.get(curTid) : null;
          const pickedOpt = (pickedOptIdx != null && curTaskObj?.clarify?.options?.[pickedOptIdx]) ? curTaskObj.clarify.options[pickedOptIdx] : null;
          if (srSummary && globalThis.__hiveSrSubmit) {
            const ok = await globalThis.__hiveSrSubmit(curTid, srSummary.cid, val);
            if (ok) {
              clearLiveComposer(e.target, activePicker(), { atts: batch, fus, qs, els });
              sessDrafts.set(dk, ''); sessFiles.set(dk, []); sessFollowUps.set(dk, []); sessQuotes.set(dk, []); sessElements.set(dk, []);
              invalidateComposerCache();
              await deps.tick?.();
            }
            return render(true);
          }
          if (pickedOpt && curTid) {
            clearLiveComposer(e.target, activePicker(), { atts: batch, fus, qs, els });
            sessDrafts.set(dk, ''); sessFiles.set(dk, []); sessFollowUps.set(dk, []); sessQuotes.set(dk, []); sessElements.set(dk, []);
            selectedClarifyOpt.delete(curTid);
            invalidateComposerCache();
            const wg = deps.markWaitingCleared?.({ taskIds: [curTid] });
            render(true);
            try {
              await deps.api(`/api/tasks/${curTid}/clarify`, { option_index: pickedOptIdx, choice: pickedOpt.label, detail: pickedOpt.detail || '', client_msg_id: makeClientMsgId(), ...(val ? { note: val } : {}) }, 'POST', { idempotent: true });
              revokeComposerPreviews(batch);
              await deps.tick?.();
              loadSessionData(a.key, a.rep.id, true);
            } catch (sendErr) {
              deps.rollbackWaitingCleared?.(wg);
              selectedClarifyOpt.set(curTid, pickedOptIdx);
              sessDrafts.set(dk, val);
              invalidateComposerCache();
              ui.toast = { title: 'Could not submit choice', detail: sendErr?.message || 'Request failed' };
            }
            return render(true);
          }
          if (!fullVal && !batch.length && !qs.length && !els.length) return;
          const effFus = [...fus];
          if (curTaskObj && curTaskObj.assignee !== 'owner' && !effFus.some(x => +x.id === +curTaskObj.id)) effFus.unshift({ id: +curTaskObj.id, title: cleanLabel(curTaskObj.title || curTaskObj.session_title || 'Untitled task') });
          const cid = makeClientMsgId(), optScope = filterScopeKey(), qPrefix = qs.map(q => String(q).split('\n').map(l => l ? `> ${l}` : '>').join('\n')).join('\n\n'), elPrefix = els.map(formatPickedElementPrompt).join('\n');
          const optId = pushOptimistic(optScope, [qPrefix, elPrefix, fullVal].filter(Boolean).join('\n\n'), batch, cid, effFus[0]);
          clearLiveComposer(e.target, activePicker(), { atts: batch, fus, qs, els });
          sessDrafts.set(dk, ''); sessFiles.set(dk, []); sessFollowUps.set(dk, []); sessQuotes.set(dk, []); sessElements.set(dk, []); sessMentions.set(dk, []);
          invalidateComposerCache();
          const targetId = curTid || a.rep.id, wg = deps.markWaitingCleared?.({ taskIds: [targetId, ...effFus.map(x => Number(x.id)).filter(n => n > 0)] });
          render(true); scrollTimelineToLatest(true);
          let payload = null;
          try {
            const attText = batch.length ? await resolveBatchAttachments(batch) : '', fuPrefix = !fullVal.includes('Follow up on ') ? effFus.map(x => `> Follow up on “${x.title}”`).join('\n') : '';
            const body = [fuPrefix, qPrefix, elPrefix, fullVal, attText].filter(Boolean).join('\n\n');
            payload = { text: body, client_msg_id: cid, ...(effFus[0]?.id ? { follows_up_task_id: effFus[0].id } : {}) };
            try { await deps.api(`/api/tasks/${targetId}/message`, payload, 'POST', { idempotent: true }); } catch (sendErr) { deps.rollbackWaitingCleared?.(wg); throw sendErr; }
            await deps.tick?.(); loadSessionData(a.key, a.rep.id, true);
            loadPromptTimeline(optScope, { slug: ui.projectSlug || a.projectSlug, repId: a.rep.id, force: true });
          } catch (err) { if (payload && isTransientOutboxError(err)) outboxCtl.enqueuePrompt({ id: cid, client_msg_id: cid, scopeKey: optScope, target: 'session', projectSlug: ui.projectSlug || a.projectSlug || '', repId: a.rep.id, endpoint: `/api/tasks/${targetId}/message`, payload, text: [qPrefix, elPrefix, fullVal].filter(Boolean).join('\n\n'), fu: effFus[0] ? { id: effFus[0].id, title: effFus[0].title } : null, at: Date.now() }, optId); else { dropOptimistic(optScope, optId, false); sessDrafts.set(dk, val); sessFiles.set(dk, batch); sessFollowUps.set(dk, fus); sessQuotes.set(dk, qs); sessElements.set(dk, els); sessMentions.set(dk, mPaths); invalidateComposerCache(); ui.toast = { title: 'Could not send message', detail: err.message }; } }
        }
        else if (fid === 'v5-sub-reply-form') {
          const subTid = Number(e.target.dataset.v5SubTaskId || 0);
          if (!subTid || !val) return;
          inp.value = '';
          const wg = deps.markWaitingCleared?.({ taskIds: [subTid] });
          try { await deps.api(`/api/tasks/${subTid}/message`, { text: val, client_msg_id: makeClientMsgId() }, 'POST', { idempotent: true }); } catch (err) { deps.rollbackWaitingCleared?.(wg); throw err; }
          await deps.tick?.();
          const a = findAgent();
          if (a) {
            loadSessionData(a.key, a.rep.id, true);
            if (ui.openSubId) loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(x => matchSub(x, ui.openSubId)));
          }
        }
        else if (fid === 'v5-decision-reply' && activeTaskId()) {
          if (!val) return;
          const tid = activeTaskId();
          inp.value = '';
          const wg = deps.markWaitingCleared?.({ taskIds: [tid] });
          render(true);
          try { await deps.api(`/api/tasks/${tid}/clarify`, { choice: val, answer: val, note: val, client_msg_id: makeClientMsgId() }, 'POST', { idempotent: true }); } catch (err) { deps.rollbackWaitingCleared?.(wg); throw err; }
          await deps.tick?.();
        }
        else if (fid === 'v5-add-obj-form') { if (!val) return; inp.value = ''; ui.addingObj = false; const v = deriveViews(deps.getState()).find(x => x.id === ui.viewId); await deps.api('/api/objects', { kind: v?.kinds?.[0] || 'note', title: val, data: { text: val } }); await deps.tick?.(); }
      } catch (err) { ui.toast = { title: 'Action failed', detail: err.message }; }
      render(true);
    });
  }

  function render(force = false, opts = {}) {
    applyBody(); if (!root || typeof document === 'undefined') return;
    if (ui.route === 'agent' && !ui.agentKey) { const a0 = findAgent(); if (a0) ui.agentKey = a0.key; }
    const ae = document.activeElement, isCompFocus = isComposerEditorEl(ae), fid = root.contains(ae) && (['INPUT', 'TEXTAREA'].includes(ae?.tagName) || isCompFocus) ? ae.id : '';
    const rpProps = rightPanel.getRenderProps();
    const shellKey = ui.overlayTaskId > 0 ? `task-canvas:${ui.overlayTaskId}` : (ui.route === 'task' ? `task:${ui.taskId}` : ui.route === 'agent' ? `agent:${ui.agentKey}:${ui.projectSlug}` : `${ui.route}:${ui.projectSlug}:${ui.viewId}`);
    const overlayKey = `${ui.overlayTaskId}`;
    const sameShell = shellKey === lastShellKey && Boolean(root.querySelector('.v5-shell'));
    const sameOverlay = overlayKey === lastOverlayKey;
    const isFocusedComposerId = fid === 'v5-session-inp' || fid === 'v5-compose-inp' || fid === 'v5-lead-start-inp';
    const keepComposerLive = !force && sameShell && isFocusedComposerId && Boolean(root.querySelector('.v5-composer-dock, #v5-home-composer'));
    if (!force && !keepComposerLive && ((fid && (fid.startsWith('sr-inp-') || isFocusedComposerId || ['v5-decision-inp', 'v5-sub-reply-inp', 'v5-new-session-prompt', 'v5-new-session-folder', 'v5-browser-url', 'v5-files-q', 'v5-file-find-inp', 'v5-file-line-inp', 'v5-term-inp', 'v5-qopen-inp'].includes(fid))) || ui.ctxMenu)) return;
    const ss = fid && !isCompFocus ? ae.selectionStart : 0, se = fid && !isCompFocus ? ae.selectionEnd : 0;
    const bgScrollEl = root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    const bgTop = bgScrollEl?.scrollTop || 0;
    const ovScrollEl = root.querySelector('.v5-task-ov-body');
    const ovTop = ovScrollEl?.scrollTop || 0;
    const st = deps.getState(), projects = deriveProjects(st), fProjects = deriveFolderProjects(st), sSessions = deriveStandaloneSessions(st), views = deriveViews(st);
    const waitCnt = computeOwnerWaitCount(st);
    if (typeof document !== 'undefined') document.title = waitCnt > 0 ? `(${waitCnt}) Hive` : 'Hive';
    let taskOutcomeHtml = '', approvalBannerHtml = '', agentSubagents = [], openSubTranscript = null, sessFollowUpsList = [], sessQuotesList = [], sessElList = [], sessAttList = [], sessMentList = [], sessDraftStr = '', taskErrorRecoveryHtml = '';
    let overlayOutcomeHtml = null, overlayApprovalHtml = '', overlayErrorRecoveryHtml = '', ovFu = null, ovQ = null, ovEl = null, ovAtt = null, ovMent = null, ovDraft = null;
    if (ui.route === 'home' && ui.openAprId) { const a = (st.approvals || []).find(x => x.id === ui.openAprId); if (a) approvalBannerHtml = deps.renderApprovals([a]); else ui.openAprId = ''; }
    const activeA = findAgent(), subTranscriptsById = new Map();
    if (activeA) {
      agentSubagents = sessionSubs.get(activeA.key) || [];
      if (rpProps.open) {
        const subIds = new Set([ui.openSubId, ...(rpProps.tabs || []).filter(t => t.kind === 'subagent' && t.subId).map(t => t.subId)].filter(Boolean));
        for (const sid of subIds) {
          const rec = subTranscripts.get(`${activeA.key}:${sid}`);
          if (rec) {
            const cleanSub = rec.subagent ? { ...rec.subagent, prompt: sanitizeSubagentText(rec.subagent.prompt), summary: sanitizeSubagentText(rec.subagent.summary) } : null;
            const cleanRows = sanitizeSubagentLogRows(rec.rows);
            const tr = { loading: rec.loading, name: rec.name, subagent: cleanSub, html: deps.renderSubagentLogs ? deps.renderSubagentLogs(cleanRows, rec.name, cleanSub, activeA.rep) : '' };
            subTranscriptsById.set(sid, tr);
            if (sid === ui.openSubId) openSubTranscript = tr;
          }
        }
      }
      sessFollowUpsList = sessFollowUps.get(activeA.key) || [];
      sessQuotesList = sessQuotes.get(activeA.key) || [];
      sessElList = sessElements.get(activeA.key) || [];
      sessAttList = sessFiles.get(activeA.key) || [];
      sessMentList = sessMentions.get(activeA.key) || [];
      sessDraftStr = sessDrafts.get(activeA.key) || '';
    }
    if (ui.route === 'agent' && activeA) {
      ui.agentTaskFilter = effectiveTaskFilter(ui.agentTaskFilter);
      if (!ui.agentKey) ui.agentKey = activeA.key;
      const tIds = new Set(activeA.tasks.map(x => +x.id)), aIds = new Set(activeA.tasks.map(x => +x.agent_id).filter(n => n > 0));
      const aps = (st.approvals || []).filter(ap => tIds.has(+ap.task_id) || aIds.has(+ap.agent_id));
      approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
    }
    const taskSubsFor = t => { if (!t || t.assignee === 'owner') return []; const sl = canonicalProjectSlug(t.project, st.projects || []), raw = sessionSubs.get(sessionGroupKey(t)) || []; return isNamedProject(sl) ? deriveProjectLead(sl, st, raw).secondarySubagents : sortSessionSubagents(raw); };
    if (ui.route === 'task' && ui.taskId) {
      const t = (st.tasks || []).find(x => +x.id === +ui.taskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        approvalBannerHtml = aps.length ? deps.renderApprovals(aps) : '';
        taskOutcomeHtml = deps.renderTaskOutcome(t, taskSubsFor(t));
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) taskErrorRecoveryHtml = deps.renderErrorRecovery(t);
        if (t.assignee !== 'owner') { const tk = taskDraftKey(t.id); sessFollowUpsList = sessFollowUps.get(tk) || []; sessQuotesList = sessQuotes.get(tk) || []; sessElList = sessElements.get(tk) || []; sessAttList = sessFiles.get(tk) || []; sessMentList = sessMentions.get(tk) || []; sessDraftStr = sessDrafts.get(tk) || ''; }
      }
    }
    if (ui.overlayTaskId > 0) {
      const t = (st.tasks || []).find(x => +x.id === +ui.overlayTaskId);
      if (t) {
        const aps = (st.approvals || []).filter(a => +a.task_id === t.id || (t.agent_id > 0 && +a.agent_id === +t.agent_id));
        overlayApprovalHtml = aps.length ? deps.renderApprovals(aps) : '';
        overlayOutcomeHtml = deps.renderTaskOutcome(t, taskSubsFor(t));
        if (t.status === 'needs' && isNeedsError(t) && deps.renderErrorRecovery) overlayErrorRecoveryHtml = deps.renderErrorRecovery(t);
        if (t.assignee !== 'owner') { const tk = taskDraftKey(t.id); ovFu = sessFollowUps.get(tk) || []; ovQ = sessQuotes.get(tk) || []; ovEl = sessElements.get(tk) || []; ovAtt = sessFiles.get(tk) || []; ovMent = sessMentions.get(tk) || []; ovDraft = sessDrafts.get(tk) || ''; }
      } else overlayOutcomeHtml = '';
    }
    const orchestratorLogsHtml = ui.route === 'alwayson_agent' && ui.alwaysOnId === 'orchestrator' ? cachedLogsHtml('__orch__', orchestratorLogs) : '';
    const tlScopeKey = filterScopeKey(), promptTimeline = timelineByScope.get(tlScopeKey) || null;
    const limitKey = `${ui.route}|${ui.projectSlug}|${ui.agentKey}|${ui.agentTaskFilter || 'prompts'}|${ui.projFilter || 'prompts'}`;
    if (limitKey !== lastTaskLimitKey) { lastTaskLimitKey = limitKey; ui.taskLimit = 60; }
    let taskChoicesChip = null;
    const detailTid = activeTaskId();
    if (detailTid > 0) {
      const dt = (st.tasks || []).find(x => +x.id === detailTid);
      if (dt && dt.status === 'needs' && !dt.has_pending_approval && !isNeedsError(dt)) {
        const srSum = hasStructuredReviewFields(dt.clarify) ? getStructuredSelectionSummary(detailTid, dt.clarify) : null;
        if (srSum) {
          taskChoicesChip = { label: srSum.label, hint: srSum.hint };
        } else if (selectedClarifyOpt.has(detailTid)) {
          const oi = selectedClarifyOpt.get(detailTid), optObj = dt.clarify?.options?.[oi];
          if (optObj) {
            taskChoicesChip = { label: '✓ 1 choice selected', hint: cleanLabel(optObj.label || '') };
            const markSel = html => html ? html.replace(new RegExp(`(<button[^>]*data-option="${oi}"[^>]*)(>)`), '$1 aria-pressed="true" class="clarify-opt picked"$2') : html;
            if (overlayOutcomeHtml) overlayOutcomeHtml = markSel(overlayOutcomeHtml);
            if (taskOutcomeHtml) taskOutcomeHtml = markSel(taskOutcomeHtml);
          } else selectedClarifyOpt.delete(detailTid);
        }
      }
    }
    const quickOpenHtml = renderQuickOpenHtml({ open: ui.quickOpen, query: ui.quickOpenQuery, files: getQuickOpenFiles(), activeIndex: ui.quickOpenIdx, projectSlug: getActiveProject(), loading: rightPanel.isFilesLoading(), fileIconSvg: fileTypeIconSvg, esc: deps.esc });
    let nextHtml = renderCalmRailShellHtml({
      state: st, ui, projects, folderProjects: fProjects, standaloneSessions: sSessions, views, market,
      rightPanel: rpProps, renderMd: deps.renderMd || null,
      taskOutcomeHtml, settingsBodyHtml: ui.settingsOpen ? deps.renderSettingsBody() : '',
      approvalBannerHtml, agentSubagents, openSubTranscript, subTranscriptsById,
      sessFollowUps: sessFollowUpsList, sessQuotes: sessQuotesList, sessElements: sessElList, sessAttachments: sessAttList, sessMentions: sessMentList, sessDraft: sessDraftStr,
      taskErrorRecoveryHtml, orchestratorLogsHtml,
      overlayOutcomeHtml, overlayApprovalHtml, overlayErrorRecoveryHtml,
      overlayFollowUps: ovFu, overlayQuotes: ovQ, overlayElements: ovEl, overlayAttachments: ovAtt, overlayMentions: ovMent, overlayDraft: ovDraft, unreadNav: ui.overlayTaskId > 0 ? unreadNav.sync(st.tasks || [], st.projects || [], ui.overlayTaskId) : null,
      taskChoicesChip, expandedThreads, collapsedThreads,
      promptTimeline, promptTimelineLoading: timelineLoading.has(tlScopeKey), promptTimelineLoadingOlder: timelineLoadingOlder.has(tlScopeKey),
      expandedTraces, expandedSteps, expandedReplies, traceCache, sessionLogsRows: activeA ? (sessionLogs.get(activeA.key) || []) : [], optimisticPrompts: optimisticPromptsByScope.get(tlScopeKey) || [],
      homeAttachments: sessFiles.get('__home__') || [], homeMentions: sessMentions.get('__home__') || [], homeDraft: sessDrafts.get('__home__') || '',
      leadAttachments: sessFiles.get(`__lead__:${ui.projectSlug || ''}`) || [], leadMentions: sessMentions.get(`__lead__:${ui.projectSlug || ''}`) || [], leadDraft: sessDrafts.get(`__lead__:${ui.projectSlug || ''}`) || '', quickOpenHtml, esc: deps.esc,
    });
    if (isTouchMobileDevice()) nextHtml = nextHtml.replace(/enterkeyhint="send"/g, 'enterkeyhint="enter"');
    nextHtml = outboxCtl.decorate(nextHtml, tlScopeKey, deps.esc);
    for (const [tgt, list] of [['home', sessFiles.get('__home__') || []], ['lead', sessFiles.get(`__lead__:${ui.projectSlug || ''}`) || []], ['session', (ovAtt ?? sessAttList) || []]]) list.forEach((it, idx) => {
      if (!it || (!it.preview && it.uploadState !== 'uploading' && it.uploadState !== 'error')) return;
      const tPat = tgt === 'session' ? '(?![^>]*data-v5-att-target)' : ` data-v5-att-target="${deps.esc(tgt)}"`;
      nextHtml = nextHtml.replace(new RegExp(`<span class="[^"]*v5-inline-chip"[^>]*data-v5-chip-key="att:${idx}"[^>]*>[\\s\\S]*?data-v5-att-rm="${idx}"${tPat}[^>]*>×<\\/button><\\/span>`, 'g'), m => decorateAttChipHtml(m, it, idx, tgt, deps.esc));
    });
    const maybeScrollTimelineInitial = () => {
      if (ui.route === 'agent' && !ui.overlayTaskId && effectiveTaskFilter(ui.agentTaskFilter) === 'prompts' && scrolledTimelineKey !== tlScopeKey && nextHtml.includes('v5-tl-group')) scrollTimelineToLatest(true);
    };
    if (!opts.overlayOnly && !(force && fid) && lastRenderedShellHtml && nextHtml === lastRenderedShellHtml && Boolean(root.innerHTML)) {
      lastShellKey = shellKey; lastOverlayKey = overlayKey;
      maybeScrollTimelineInitial();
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
    const syncChips = (curDock, nxtDock, cacheKey = '', isOuter = false) => syncComposerDockChips(curDock, nxtDock, patchCache, cacheKey, isOuter);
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
        const ovFocused = Boolean(curOvDock && fid === 'v5-session-inp' && curOvDock.contains?.(ae));
        if (!ovFocused) {
          if (curOvDock && nxtOvDock) patchInner('ov-comp', curOvDock, nxtOvDock);
          else if (!curOvDock && nxtOvDock) { root.querySelector('.v5-task-modal')?.appendChild(nxtOvDock.cloneNode(true)); patchCache.set('ov-comp', nxtOvDock.innerHTML); }
          else if (curOvDock && !nxtOvDock) { curOvDock.remove(); patchCache.delete('ov-comp'); }
        } else syncChips(curOvDock, nxtOvDock, 'ov-comp', false);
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
        const bgFocused = Boolean(bgDock && (fid === 'v5-session-inp' || fid === 'v5-lead-start-inp') && bgDock.contains?.(ae));
        if (bgDock && nxtBgDock) { if (!bgFocused && patchCache.get('bg-dock') !== nxtBgDock.outerHTML) { bgDock.outerHTML = nxtBgDock.outerHTML; patchCache.set('bg-dock', nxtBgDock.outerHTML); } else if (bgFocused) syncChips(bgDock, nxtBgDock, 'bg-dock', true); }
        for (const row of root.querySelectorAll('.v5-shell [data-v5-task]')) {
          const nxtRow = tpl.content.querySelector(`.v5-shell [data-v5-task="${row.dataset.v5Task}"]`);
          if (nxtRow && row.className !== nxtRow.className) row.className = nxtRow.className;
          const dCur = row.querySelector('.v5-st') || row.querySelector('.v5-dot'), dNxt = nxtRow?.querySelector('.v5-st') || nxtRow?.querySelector('.v5-dot');
          if (dCur && dNxt && dCur.outerHTML !== dNxt.outerHTML) dCur.outerHTML = dNxt.outerHTML;
        }
        lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
        return;
      }
      const railEl = root.querySelector('#v5-rail');
      patchInner('rail', railEl, tpl.content.querySelector('#v5-rail'), { scrollHost: railEl });
      patchInner('sub-bar', root.querySelector('.v5-sub-bar'), tpl.content.querySelector('.v5-sub-bar'));
      const curAgentScroll = root.querySelector('.v5-agent-scroll'), nxtAgentScroll = tpl.content.querySelector('.v5-agent-scroll');
      if (curAgentScroll && nxtAgentScroll) {
        const curCanvas = curAgentScroll.querySelector('.v5-canvas, .v5-canvas-wide'), nxtCanvas = nxtAgentScroll.querySelector('.v5-canvas, .v5-canvas-wide');
        if (curCanvas && nxtCanvas && curCanvas.className === nxtCanvas.className) { if (patchCache.get('bg-canvas') !== nxtCanvas.innerHTML && patchTimelineListInPlace(curCanvas, nxtCanvas)) patchCache.set('bg-canvas', nxtCanvas.innerHTML); else patchInner('bg-canvas', curCanvas, nxtCanvas, { scrollHost: curAgentScroll, keepDetails: true }); }
        else patchInner('bg-scroll', curAgentScroll, nxtAgentScroll, { scrollHost: curAgentScroll, keepDetails: true });
        const curDock = root.querySelector('.v5-shell .v5-composer-dock'), nxtDock = tpl.content.querySelector('.v5-shell .v5-composer-dock');
        const bgFocused = Boolean(curDock && ['v5-session-inp', 'v5-lead-start-inp', 'v5-compose-inp'].includes(fid) && curDock.contains?.(ae));
        if (curDock && nxtDock) { if (!bgFocused && patchCache.get('bg-dock') !== nxtDock.outerHTML) { curDock.outerHTML = nxtDock.outerHTML; patchCache.set('bg-dock', nxtDock.outerHTML); } else if (bgFocused) syncChips(curDock, nxtDock, 'bg-dock', true); }
        else if (!curDock && nxtDock) { curAgentScroll.parentElement?.appendChild?.(nxtDock.cloneNode(true)); patchCache.set('bg-dock', nxtDock.outerHTML); }
        else if (curDock && !nxtDock) { curDock.remove(); patchCache.delete('bg-dock'); }
      } else {
        const curMain = root.querySelector('#v5-main'), nxtMain = tpl.content.querySelector('#v5-main');
        if (curMain && nxtMain) {
          const curCanvas = curMain.querySelector('.v5-canvas, .v5-canvas-wide'), nxtCanvas = nxtMain.querySelector('.v5-canvas, .v5-canvas-wide');
          const layoutChanged = Boolean(curAgentScroll) !== Boolean(nxtAgentScroll)
            || Boolean(curMain.querySelector('.v5-composer-dock')) !== Boolean(nxtMain.querySelector('.v5-composer-dock'));
          const curHomeComp = curCanvas?.querySelector?.('#v5-home-composer'), nxtHomeComp = nxtCanvas?.querySelector?.('#v5-home-composer');
          if (!layoutChanged && curHomeComp && nxtHomeComp && fid === 'v5-compose-inp' && curHomeComp.contains?.(ae)) {
            syncChips(curHomeComp, nxtHomeComp);
            patchCache.set('bg-main-canvas', nxtCanvas.innerHTML);
          } else if (!layoutChanged && curCanvas && nxtCanvas && curCanvas.className === nxtCanvas.className) patchInner('bg-main-canvas', curCanvas, nxtCanvas, { scrollHost: curMain, keepDetails: true });
          else patchInner('bg-main', curMain, nxtMain, { scrollHost: curMain, keepDetails: true });
        }
      }
      patchOvSlot(tpl);
      // Patch right-side inspector panel in place (preserving #v5-browser-frame when src is unchanged)
      const curRp = root.querySelector('#v5-rpanel'), nxtRp = tpl.content.querySelector('#v5-rpanel');
      const curScrim = root.querySelector('.v5-rp-scrim'), nxtScrim = tpl.content.querySelector('.v5-rp-scrim');
      if (curRp && nxtRp) {
        if (curRp.className !== nxtRp.className) curRp.className = nxtRp.className;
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
      const curQo = root.querySelector('#v5-qopen-slot .v5-qopen'), nxtQo = tpl.content.querySelector('#v5-qopen-slot .v5-qopen');
      if (curQo && nxtQo && fid === 'v5-qopen-inp') {
        patchInner('qopen-list', curQo.querySelector('.v5-qopen-list'), nxtQo.querySelector('.v5-qopen-list'));
        const cLn = curQo.querySelector('.v5-qopen-line'), nLn = nxtQo.querySelector('.v5-qopen-line');
        if (cLn && nLn) { cLn.hidden = nLn.hidden; cLn.textContent = nLn.textContent; }
      } else patchInner('qopen-slot', root.querySelector('#v5-qopen-slot'), tpl.content.querySelector('#v5-qopen-slot'));
      const curSet = root.querySelector('.v5-backdrop[data-v5-close-modal="backdrop"]'), nxtSet = tpl.content.querySelector('.v5-backdrop[data-v5-close-modal="backdrop"]');
      if (curSet && nxtSet) patchInner('settings-body', curSet.querySelector('.v5-modal-body'), nxtSet.querySelector('.v5-modal-body'), { scrollHost: curSet.querySelector('.v5-modal-body') });
      else if (!curSet && nxtSet) { root.appendChild(nxtSet.cloneNode(true)); patchCache.set('settings-body', nxtSet.querySelector('.v5-modal-body')?.innerHTML ?? ''); }
      else if (curSet && !nxtSet) { curSet.remove(); patchCache.delete('settings-body'); }
      const curToast = root.querySelector('.v5-toast'), nxtToast = tpl.content.querySelector('.v5-toast');
      if (curToast && nxtToast) patchInner('toast', curToast, nxtToast);
      else if (!curToast && nxtToast) { root.appendChild(nxtToast.cloneNode(true)); patchCache.set('toast', nxtToast.innerHTML); }
      else if (curToast && !nxtToast) { curToast.remove(); patchCache.delete('toast'); }
      lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
      maybeScrollTimelineInitial();
      syncMobileComposerAttrs();
      return;
    }
    if (nextHtml !== lastRenderedShellHtml || !root.innerHTML) {
      root.innerHTML = nextHtml;
      patchCache.clear();
    }
    lastShellKey = shellKey; lastOverlayKey = overlayKey; lastRenderedShellHtml = nextHtml;
    if (canTemplate) {
      for (const [k, s, outer] of [['rail', '#v5-rail'], ['sub-bar', '.v5-sub-bar'], ['bg-canvas', '.v5-agent-scroll .v5-canvas'], ['bg-scroll', '.v5-agent-scroll'], ['bg-main-canvas', '#v5-main .v5-canvas, #v5-main .v5-canvas-wide'], ['bg-main', '#v5-main'], ['bg-dock', '.v5-shell .v5-composer-dock', true], ['ov-slot', '#v5-overlay-slot'], ['ov-head', '.v5-task-ov-head'], ['ov-comp', '.v5-task-modal .v5-composer-dock'], ['ctx-slot', '#v5-ctx-slot'], ['qopen-slot', '#v5-qopen-slot'], ['rp-head', '#v5-rpanel .v5-rp-head'], ['rp-body', '#v5-rpanel .v5-rp-body'], ['settings-body', '.v5-backdrop[data-v5-close-modal="backdrop"] .v5-modal-body'], ['toast', '.v5-toast']]) {
        const el = root.querySelector(s); patchCache.set(k, el ? (outer ? el.outerHTML : el.innerHTML) : '');
      }
      patchCache.set('ov-body', root.querySelector('.v5-task-ov-inner')?.innerHTML ?? root.querySelector('.v5-task-ov-body')?.innerHTML ?? '');
    }
    const nextBg = root.querySelector('.v5-agent-scroll') || root.querySelector('#v5-main');
    if (nextBg && sameShell) nextBg.scrollTop = bgTop;
    const nextOv = root.querySelector('.v5-task-ov-body');
    if (nextOv && sameOverlay) nextOv.scrollTop = ovTop;
    maybeScrollTimelineInitial();
    if (fid && (sameShell || sameOverlay)) { const nxt = root.querySelector(`#${CSS.escape(fid)}`); if (nxt) { nxt.focus(); if (!isCompFocus) { try { nxt.setSelectionRange(ss, se); } catch {} } } }
    syncMobileComposerAttrs();
  }

  bindVisualViewport(typeof window !== 'undefined' ? window : globalThis, typeof document !== 'undefined' ? document : null);

  if (typeof window !== 'undefined' && window.addEventListener) {
    window.addEventListener('message', e => rightPanel.handleMessage(e));
  }
  if (typeof document !== 'undefined') document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key === ',') { e.preventDefault(); ui.settingsOpen = !ui.settingsOpen; if (ui.settingsOpen) deps.ensureSettingsData?.(); render(true); }
    else if (!ui.settingsOpen && isQuickOpenShortcut(e)) { e.preventDefault(); e.stopPropagation?.(); openQuickOpen(); }
    else if (ui.overlayTaskId > 0 && !document.getElementById('img-lightbox')?.open && unreadShortcutDelta(e)) { e.preventDefault(); stepUnread(unreadShortcutDelta(e)); }
    else if (!ui.settingsOpen && isFocusComposerShortcut(e)) { if (focusComposer()) { e.preventDefault(); e.stopPropagation?.(); } }
    else if (!ui.settingsOpen && !ui.overlayTaskId && isToggleRightPanelShortcut(e)) { e.preventDefault(); e.stopPropagation?.(); rightPanel.setOpen(!rightPanel.isOpen()); }
    else if (!ui.settingsOpen && !ui.overlayTaskId && isReviewUnreadShortcut(e)) { if (reviewUnread()) { e.preventDefault(); e.stopPropagation?.(); } }
    else if (!ui.settingsOpen && !ui.overlayTaskId && (ui.route === 'project' || ui.route === 'agent') && filterShortcutIndex(e) >= 0) {
      const nextF = TASK_FILTER_IDS[filterShortcutIndex(e)];
      e.preventDefault(); e.stopPropagation?.();
      if (ui.route === 'project') { ui.projFilter = nextF; saveTaskFilter(`project:${ui.projectSlug || 'general'}`, nextF, filterMem); }
      else { scrolledTimelineKey = ''; ui.agentTaskFilter = nextF; saveTaskFilter(filterScopeKey(), nextF, filterMem); if (nextF === 'prompts') loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: findAgent()?.rep?.id || ui.agentRepId, force: false }); else { const sc = root?.querySelector?.('.v5-agent-scroll'); if (sc) sc.scrollTop = 0; } }
      ui.taskLimit = 60; render(true);
    }
    else if (e.key === 'Escape') {
      if (document.querySelector('dialog[open]')) return;
      if (ui.quickOpen) { e.preventDefault(); ui.quickOpen = false; render(true); }
      else if (ui.ctxMenu) { e.preventDefault(); ui.ctxMenu = null; render(true); }
      else if (ui.settingsOpen) { e.preventDefault(); ui.settingsOpen = false; render(true); }
      else if (ui.overlayTaskId) { e.preventDefault(); closeTaskOverlay(); }
      else if (rightPanel.isFullscreen()) { e.preventDefault(); rightPanel.setFullscreen(false); }
      else if (ui.drawerOpen) { e.preventDefault(); ui.drawerOpen = false; render(true); }
    }
  });
  const outboxCtl = createOutboxController({ storage: deps.storage, api: deps.api, tick: deps.tick, optimisticPromptsByScope, timelineByScope, getScopeKey: filterScopeKey, onToast: t => { ui.toast = t; }, onRender: render, win: deps.window || (typeof window !== 'undefined' ? window : globalThis), doc: deps.document || (typeof document !== 'undefined' ? document : null), onDelivered: () => { const a = findAgent(); if (a) { loadSessionData(a.key, a.rep.id, true); loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug || a.projectSlug, repId: a.rep.id, force: true }); } else if (isNamedProject(ui.projectSlug)) loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: 0, force: true }); } });
  parseHash(); applyBody();
  return {
    isActive: () => !isLegacyMode(), flushOutbox: outboxCtl.flush, getOutbox: () => outboxCtl.list(), render, openTask, openTaskOverlay, closeTaskOverlay, stepUnread, reviewUnread, focusComposer, openQuickOpen, getMentionMenu: () => mentionMenu, openProject, openAgent, openAgentForTask, openSubagent, followUpTask, quoteText, pickElement, getActiveProject,
    openFile: (path, opts) => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.openFile(path, opts); },
    openDiffTab: (path, opts) => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.openDiffTab(path, opts); },
    openBrowser: url => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.setOpen(true, 'browser'); if (url) rightPanel.navigateBrowser(url); },
    openBrowserUrl: url => { if (ui.overlayTaskId) closeTaskOverlay(); rightPanel.setOpen(true, 'browser'); if (url) rightPanel.navigateBrowser(url); },
    openRightPanel: tab => rightPanel.setOpen(true, tab || ''),
    closeRightPanel: () => rightPanel.setOpen(false),
    toggleRightPanel: () => rightPanel.setOpen(!rightPanel.isOpen()),
    openEmptyRightPanelTab: () => rightPanel.openEmptyTab(),
    addRightPanelTab: spec => rightPanel.addTab(spec),
    closeRightPanelTab: id => rightPanel.closeTab(id),
    getRightPanelTabs: () => rightPanel.getTabs(),
    getTaskId: () => activeTaskId(),
    getFollowUpsFor: t => (t ? (sessFollowUps.get(sessionGroupKey(t)) || []) : []),
    openSettings: () => { ui.settingsOpen = true; ui.drawerOpen = false; deps.ensureSettingsData?.(); render(true); },
    closeSettings: () => { ui.settingsOpen = false; render(true); },
    openRoute: r => { leaveCurrentTask(); scrolledTimelineKey = ''; ui.route = r; ui.drawerOpen = false; setHash(buildHash()); if (r === 'addons') loadMarket(); render(true); },
    openView: id => { leaveCurrentTask(); scrolledTimelineKey = ''; ui.route = 'view'; ui.viewId = id; ui.drawerOpen = false; setHash(buildHash()); render(true); },
    sync: () => {
      if (outboxCtl.list().length) outboxCtl.flush();
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) {
          if (!ui.agentKey) { ui.agentKey = a.key; ui.agentRepId = a.rep.id; }
          loadSessionData(a.key, a.rep.id, true, false);
          if (effectiveTaskFilter(ui.agentTaskFilter) === 'prompts') loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug || a.projectSlug, repId: a.rep.id, force: true });
          if (rightPanel.isOpen() && (rightPanel.getTab() === 'subagents' || rightPanel.getTab() === 'subagent') && ui.openSubId) {
            const curS = getMergedSubs(a).find(s => matchSub(s, ui.openSubId));
            if (curS && isSubWorking(curS)) loadSubTranscript(a.key, a.rep.id, ui.openSubId, curS);
          }
        } else if (isNamedProject(ui.projectSlug) && effectiveTaskFilter(ui.agentTaskFilter) === 'prompts') {
          loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: 0, force: false });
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
      const prevTask = activeTaskId(); parseHash(); const nextTask = activeTaskId(); scrolledTimelineKey = '';
      if (prevTask && nextTask !== prevTask) leaveTaskId(prevTask, nextTask);
      if (nextTask) { markVisitReadIfNeeded(nextTask); loadTask(nextTask); }
      rightPanel.syncProject(ui.projectSlug, getScopeKey());
      if (ui.route === 'agent') {
        const a = findAgent();
        if (a) { loadSessionData(a.key, a.rep.id, true); loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug || a.projectSlug, repId: a.rep.id, force: false }); if (ui.openSubId) loadSubTranscript(a.key, a.rep.id, ui.openSubId, getMergedSubs(a).find(s => matchSub(s, ui.openSubId))); }
        else if (ui.agentRepId) { loadSessionData(`t:${ui.agentRepId}`, ui.agentRepId, true); loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: ui.agentRepId, force: false }); }
        else if (isNamedProject(ui.projectSlug)) { loadPromptTimeline(filterScopeKey(), { slug: ui.projectSlug, repId: 0, force: false }); }
      } else if (ui.route === 'alwayson_agent' && ui.alwaysOnId === 'orchestrator') {
        loadOrchestratorLogs();
      }
      render(true);
    },
  };
}
