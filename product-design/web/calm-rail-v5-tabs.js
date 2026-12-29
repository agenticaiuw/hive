// Dynamic right-sidebar tab state (Antigravity-style single empty New Tab launcher), per-scope persistence, and tab bar renderer.
import { fileTypeIconSvg, isSubOwnerWaiting, isSubWorking } from './calm-rail-v5-model.js';
import { parseFileLineTarget } from './trace-craft.js';

export const RP_TABS_KEY_PREFIX = 'hive.v5.rightPanelTabs.';
export const RP_VALID_KINDS = ['empty', 'files', 'file', 'changes', 'subagents', 'subagent', 'browser', 'terminal'];
const ico = (b, sz = 13, sw = 1.9) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
const PLUS_IC = ico('<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>');

export const defaultRpTabs = () => [{ id: 'empty:1', kind: 'empty', title: 'New Tab', fullTitle: 'New Tab', closable: true }];
export const fileBaseName = p => parseFileLineTarget(p).path.split(/[\\/]/).filter(Boolean).pop() || 'File';
const shortHost = u => String(u || '').replace(/^https?:\/\/(?:www\.)?/i, '').replace(/\/$/, '').slice(0, 22) || 'Browser';
export const scopeStorageKey = scope => `${RP_TABS_KEY_PREFIX}${String(scope || '').trim().toLowerCase().replace(/[^a-z0-9._:-]+/g, '_') || 'global'}`;

export function normalizeRpTab(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const kind = String(raw.kind || '').trim(), id = String(raw.id || (kind === 'empty' ? 'empty:1' : kind)).trim();
  if (!RP_VALID_KINDS.includes(kind) || !id) return null;
  const path = kind === 'file' ? String(raw.path || '').trim() : '';
  const subId = kind === 'subagent' ? String(raw.subId || '').trim() : '';
  const url = kind === 'browser' ? String(raw.url || '').trim() : '';
  const def = { empty: 'New Tab', files: 'Files', changes: 'Changes', subagents: 'Subagents', terminal: 'Terminal', browser: url ? shortHost(url) : 'Browser', file: fileBaseName(path), subagent: 'Subagent' }[kind];
  const title = String(raw.title || def).trim() || def;
  return { id, kind, title, fullTitle: String(raw.fullTitle || path || url || title).trim(), closable: true, ...(path ? { path } : {}), ...(subId ? { subId } : {}), ...(url ? { url } : {}) };
}

export function loadPersistedRpTabs(scope, fallbackTab = '') {
  try {
    const raw = globalThis.localStorage?.getItem?.(scopeStorageKey(scope));
    if (raw) {
      const p = JSON.parse(raw), seen = new Set();
      const ded = (Array.isArray(p?.tabs) ? p.tabs : []).map(normalizeRpTab).filter(t => t && !seen.has(t.id) && (seen.add(t.id), true));
      if (ded.length) return { tabs: ded, activeTabId: ded.some(t => t.id === p?.activeTabId) ? p.activeTabId : ded[0].id };
    }
  } catch {}
  if (fallbackTab && fallbackTab !== 'empty' && ['files', 'changes', 'subagents', 'browser', 'terminal'].includes(fallbackTab)) {
    const t = normalizeRpTab({ id: fallbackTab, kind: fallbackTab, closable: true });
    return { tabs: [t], activeTabId: t.id };
  }
  const tabs = defaultRpTabs();
  return { tabs, activeTabId: tabs[0].id };
}

export function savePersistedRpTabs(scope, tabs, activeTabId) {
  try {
    const compact = (tabs || []).map(t => ({ id: t.id, kind: t.kind, title: t.title, closable: true, ...(t.path ? { path: t.path } : {}), ...(t.subId ? { subId: t.subId } : {}), ...(t.url ? { url: t.url } : {}) }));
    globalThis.localStorage?.setItem?.(scopeStorageKey(scope), JSON.stringify({ tabs: compact, activeTabId }));
  } catch {}
}

export function createDynamicTabsState(initialScope = 'global', initialTab = '') {
  let scope = String(initialScope || 'global').trim() || 'global', browserSeq = 1, emptySeq = 1, termSeq = 1;
  let { tabs, activeTabId } = loadPersistedRpTabs(scope, initialTab);
  const fileStates = new Map(), browserStates = new Map(), terminalStates = new Map();
  const mkFile = (path = '', line = null, lineEnd = null, viewMode = 'file', inlineDiff = '') => ({ path, project: '', loading: false, error: '', data: null, mode: line ? 'raw' : 'rendered', viewMode: viewMode === 'diff' ? 'diff' : 'file', diff: String(inlineDiff || ''), diffLoading: false, diffLoaded: Boolean(inlineDiff), copied: false, findOpen: false, findQuery: '', targetLine: line || null, targetLineEnd: lineEnd || null, jumpSeq: line ? 1 : 0, seq: 0 });
  const mkBrowser = (url = '') => ({ url, draftUrl: url, pickMode: false, history: url ? [url] : [], historyIdx: url ? 0 : -1, reloadSeq: 0, links: { saved: [], discovered: [] }, linksLoading: false, consoleErrors: [] });
  const mkTerminal = () => ({ cmdDraft: '', running: false, entries: [], cwd: '' });
  const hydrate = () => {
    for (const t of tabs) {
      if (t.kind === 'file' && !fileStates.has(t.id)) fileStates.set(t.id, mkFile(t.path));
      if (t.kind === 'browser' && !browserStates.has(t.id)) browserStates.set(t.id, mkBrowser(t.url));
      if (t.kind === 'terminal' && !terminalStates.has(t.id)) terminalStates.set(t.id, mkTerminal());
      const em = String(t.id).match(/^empty:(\d+)$/); if (em) emptySeq = Math.max(emptySeq, Number(em[1]));
      const bm = String(t.id).match(/^browser-(\d+)$/); if (bm) browserSeq = Math.max(browserSeq, Number(bm[1]));
      const tm = String(t.id).match(/^terminal-(\d+)$/); if (tm) termSeq = Math.max(termSeq, Number(tm[1]));
    }
  };
  hydrate();
  const persist = () => savePersistedRpTabs(scope, tabs, activeTabId);
  const getActiveTab = () => tabs.find(t => t.id === activeTabId) || tabs[0] || null;

  const buildSpecTab = (spec = {}, excludeId = '') => {
    const kind = String(spec.kind || '').trim();
    if (!RP_VALID_KINDS.includes(kind)) return null;
    if (kind === 'empty') { let id = `empty:${++emptySeq}`; while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `empty:${++emptySeq}`; return { tab: normalizeRpTab({ id, kind: 'empty', title: 'New Tab', closable: true }), reuse: null }; }
    if (['files', 'changes', 'subagents'].includes(kind)) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); return ex ? { tab: ex, reuse: ex } : { tab: normalizeRpTab({ id: kind, kind, closable: true }), reuse: null }; }
    if (kind === 'file') {
      const parsed = parseFileLineTarget(spec.path || ''), cleanPath = parsed.path, line = Number(spec.line || parsed.line || 0) || null, lineEnd = Number(spec.lineEnd || parsed.lineEnd || 0) || null, vMode = spec.viewMode === 'diff' ? 'diff' : 'file', inlDiff = String(spec.inlineDiff || spec.diff || '');
      if (!cleanPath) return buildSpecTab({ kind: 'files' }, excludeId);
      const id = `file:${cleanPath}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; const st = fileStates.get(id) || (fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)), fileStates.get(id)); if (spec.viewMode) st.viewMode = vMode; if (inlDiff) { st.diff = inlDiff; st.diffLoaded = true; st.diffLoading = false; } if (line) { st.targetLine = line; st.targetLineEnd = lineEnd; st.mode = 'raw'; st.jumpSeq = (st.jumpSeq || 0) + 1; } return { tab: ex, reuse: ex }; }
      const tab = normalizeRpTab({ id, kind: 'file', path: cleanPath, title: spec.title || fileBaseName(cleanPath), fullTitle: cleanPath, closable: true });
      fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)); return { tab, reuse: null };
    }
    if (kind === 'subagent') {
      const subId = String(spec.subId || '').trim(); if (!subId) return buildSpecTab({ kind: 'subagents' }, excludeId);
      const id = `subagent:${subId}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; return { tab: ex, reuse: ex }; }
      return { tab: normalizeRpTab({ id, kind: 'subagent', subId, title: spec.title || 'Subagent', fullTitle: spec.title || subId, closable: true }), reuse: null };
    }
    const isTerm = kind === 'terminal', stMap = isTerm ? terminalStates : browserStates;
    if (!spec.forceNew) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); if (ex) { if (!stMap.has(ex.id)) stMap.set(ex.id, isTerm ? mkTerminal() : mkBrowser(ex.url)); return { tab: ex, reuse: ex }; } }
    let id = tabs.some(t => t.id === kind && t.id !== excludeId) ? `${kind}-${isTerm ? ++termSeq : ++browserSeq}` : kind;
    while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `${kind}-${isTerm ? ++termSeq : ++browserSeq}`;
    const url = isTerm ? '' : String(spec.url || '').trim(), tab = normalizeRpTab({ id, kind, ...(url ? { url } : {}), title: spec.title || (isTerm ? 'Terminal' : (url ? shortHost(url) : 'Browser')), closable: true });
    stMap.set(id, isTerm ? mkTerminal() : mkBrowser(url)); return { tab, reuse: null };
  };
  const openEmptyTab = () => { const ex = tabs.find(t => t.kind === 'empty'); if (ex) { activeTabId = ex.id; persist(); return ex; } const built = buildSpecTab({ kind: 'empty' }); tabs = [...tabs, built.tab]; activeTabId = built.tab.id; persist(); return built.tab; };
  const replaceTab = (tabId, spec = {}) => {
    const idx = tabs.findIndex(t => t.id === tabId); if (idx < 0) return addTab(spec);
    const built = buildSpecTab(spec, tabId); if (!built) return null;
    fileStates.delete(tabId); browserStates.delete(tabId); terminalStates.delete(tabId);
    if (built.reuse) { tabs = tabs.filter(t => t.id !== tabId); activeTabId = built.reuse.id; persist(); return built.reuse; }
    const next = [...tabs]; next[idx] = built.tab; tabs = next; activeTabId = built.tab.id; persist(); return built.tab;
  };
  const addTab = (spec = {}) => {
    const kind = String(spec.kind || '').trim(); if (!RP_VALID_KINDS.includes(kind)) return null;
    if (kind === 'empty') return openEmptyTab();
    const cur = getActiveTab(); if (cur?.kind === 'empty' && !spec.keepEmpty) return replaceTab(cur.id, spec);
    const built = buildSpecTab(spec); if (!built) return null;
    if (built.reuse) { activeTabId = built.reuse.id; persist(); return built.reuse; }
    tabs = [...tabs, built.tab]; activeTabId = built.tab.id; persist(); return built.tab;
  };
  const closeTab = tabId => {
    const idx = tabs.findIndex(t => t.id === tabId); if (idx < 0) return false;
    const removed = tabs[idx]; tabs = tabs.filter(t => t.id !== tabId); fileStates.delete(tabId); browserStates.delete(tabId); terminalStates.delete(tabId);
    if (!tabs.length) tabs = defaultRpTabs();
    if (activeTabId === removed.id) activeTabId = (tabs[Math.max(0, idx - 1)] || tabs[0]).id;
    persist(); return true;
  };
  const activateTab = tabId => { const hit = tabs.find(t => t.id === tabId); if (!hit) return false; activeTabId = hit.id; persist(); return true; };
  const switchScope = nextScope => { const n = String(nextScope || 'global').trim() || 'global'; if (n === scope) return false; persist(); scope = n; const l = loadPersistedRpTabs(scope, ''); tabs = l.tabs; activeTabId = l.activeTabId; hydrate(); return true; };
  const updateTabMeta = (tabId, patch = {}) => { const t = tabs.find(x => x.id === tabId); if (!t) return; if (patch.title) t.title = String(patch.title).trim(); if (patch.fullTitle) t.fullTitle = String(patch.fullTitle).trim(); if (patch.url !== undefined) { t.url = String(patch.url || '').trim(); if (t.kind === 'browser' && t.url && !patch.title) t.title = shortHost(t.url); } persist(); };
  return {
    getScope: () => scope, getTabs: () => tabs.map(t => ({ ...t })), getActiveTabId: () => activeTabId, getActiveTab,
    isAddMenuOpen: () => false, setAddMenuOpen: () => {},
    getFileState: id => (fileStates.has(id) ? fileStates.get(id) : (fileStates.set(id, mkFile(tabs.find(t => t.id === id)?.path)), fileStates.get(id))),
    getBrowserState: id => (browserStates.has(id) ? browserStates.get(id) : (browserStates.set(id, mkBrowser(tabs.find(t => t.id === id)?.url)), browserStates.get(id))),
    getTerminalState: id => (terminalStates.has(id) ? terminalStates.get(id) : (terminalStates.set(id, mkTerminal()), terminalStates.get(id))),
    openEmptyTab, replaceTab, addTab, closeTab, activateTab, switchScope, updateTabMeta, persist,
  };
}

export function renderDynamicRpTabBarHtml({ tabs = null, activeTabId = '', fallbackTab = '', subagents = [], changesState = {}, browserState = {}, browserStatesById = null, esc }) {
  let list = Array.isArray(tabs) && tabs.length ? tabs : null, curId = activeTabId || '';
  if (!list) {
    if (fallbackTab && fallbackTab !== 'empty' && RP_VALID_KINDS.includes(fallbackTab)) {
      list = [normalizeRpTab({ id: fallbackTab, kind: fallbackTab, url: fallbackTab === 'browser' ? (browserState?.url || '') : '', closable: true })];
      curId = list[0].id;
    } else {
      list = defaultRpTabs();
      curId = list[0].id;
    }
  } else if (!list.some(t => t.id === curId)) curId = list[0].id;
  const ownerWait = (subagents || []).filter(isSubOwnerWaiting).length;
  const runningCnt = (subagents || []).filter(isSubWorking).length;
  const changedCnt = Array.isArray(changesState?.files) ? changesState.files.length : 0;
  const tabHtml = list.map(t => {
    const isOn = t.id === curId;
    let label = t.title, lead = '';
    if (t.kind === 'subagents') {
      label = ownerWait > 0 ? `Subagents (${ownerWait} waiting)` : (runningCnt > 0 ? `Subagents (${runningCnt})` : 'Subagents');
      if (ownerWait > 0) lead = '<span class="v5-dot cobalt" aria-hidden="true"></span>';
    }
    else if (t.kind === 'changes') label = changedCnt > 0 ? `Changes (${changedCnt})` : 'Changes';
    else if (t.kind === 'file') lead = fileTypeIconSvg(t.path || t.title);
    else if (t.kind === 'browser') { const liveUrl = String((browserStatesById?.get?.(t.id) || (isOn ? browserState : null))?.url || t.url || '').trim(); if (liveUrl) lead = '<span class="v5-dot good" aria-hidden="true"></span>'; label = t.title || (liveUrl ? shortHost(liveUrl) : 'Browser'); }
    const btn = `<button type="button" class="v5-rp-tab${isOn ? ' on' : ''}" data-v5-rp-tab-id="${esc(t.id)}" data-v5-rptab="${esc(t.kind)}" role="tab" aria-selected="${isOn}" title="${esc(t.fullTitle || label)}">${lead}<span class="v5-rp-tab-lbl">${esc(label)}</span></button>`;
    return `<span class="v5-rp-tab-wrap${isOn ? ' on' : ''}" data-v5-rp-tab-wrap="${esc(t.id)}">${btn}<button type="button" class="v5-rp-tab-x" data-v5-rp-close-tab="${esc(t.id)}" aria-label="Close ${esc(label)}" title="Close tab">×</button></span>`;
  }).join('');
  const addBtn = `<span class="v5-rp-add-wrap"><button type="button" class="v5-rp-add-btn" data-v5-rp-add="1" aria-label="New tab" title="New tab">${PLUS_IC}</button></span>`;
  return { html: `<div class="v5-rp-tabs-bar"><div class="v5-rp-tabs" role="tablist" aria-label="Inspector tabs">${tabHtml}</div>${addBtn}</div>`, activeTab: list.find(t => t.id === curId) || list[0] };
}

const prefetchStateByFetcher = new WeakMap();
/** Prefetch task outcomes with in-flight deduplication and bounded concurrency (<= 3). */
export function prefetchTaskOutcomes(ids = [], fetcher, { isCached = null, maxConcurrency = 3 } = {}) {
  if (typeof fetcher !== 'function') return Promise.resolve([]);
  let st = prefetchStateByFetcher.get(fetcher);
  if (!st) { st = { active: 0, inFlight: new Map(), queue: [] }; prefetchStateByFetcher.set(fetcher, st); }
  const cap = Math.max(1, Math.min(3, Number(maxConcurrency) || 3)), out = [];
  for (const raw of ids || []) {
    const obj = raw && typeof raw === 'object' ? raw : null, id = Number(obj ? obj.id : raw) || 0;
    if (!(id > 0) || (obj && obj.outcome_complete === true) || isCached?.(id)) continue;
    if (st.inFlight.has(id)) { out.push(st.inFlight.get(id)); continue; }
    let done; const p = new Promise(r => { done = r; });
    st.inFlight.set(id, p); st.queue.push({ id, done }); out.push(p);
  }
  const pump = () => {
    while (st.active < cap && st.queue.length) {
      const job = st.queue.shift();
      if (isCached?.(job.id)) { st.inFlight.delete(job.id); job.done(null); continue; }
      st.active++;
      Promise.resolve().then(() => fetcher(job.id)).catch(() => null).then(res => {
        st.inFlight.delete(job.id); st.active = Math.max(0, st.active - 1); job.done(res); pump();
      });
    }
  };
  pump();
  return Promise.all(out);
}
export function collectPrefetchTaskIds(tasks = [], limit = 8) {
  const list = (tasks || []).filter(t => t && t.status !== 'dropped' && t.assignee !== 'owner' && t.outcome_complete !== true);
  const unread = x => Boolean(x.status === 'done' && !(Number(x.reviewed_at) > 0 && Number(x.reviewed_at) >= Number(x.updated)));
  return [...list].sort((a, b) => (unread(a) === unread(b) ? ((+(b.updated || b.at || 0) - +(a.updated || a.at || 0)) || (+b.id - +a.id)) : (unread(a) ? -1 : 1))).slice(0, Math.max(1, Number(limit) || 8));
}
export function adjacentPrefetchIds(taskId, queueIds = [], fallbackTasks = []) {
  const num = Number(taskId) || 0, seen = new Set([num]), out = [];
  const push = item => { const id = Number(item && typeof item === 'object' ? item.id : item) || 0; if (id > 0 && !seen.has(id) && !(item?.outcome_complete === true)) { seen.add(id); out.push(item); } };
  const q = (queueIds || []).map(Number).filter(n => n > 0), qi = q.indexOf(num);
  if (qi >= 0) for (const d of [-1, 1, 2]) if (q[qi + d]) push(q[qi + d]);
  const vis = (fallbackTasks || []).filter(t => t && t.status !== 'dropped' && t.assignee !== 'owner'), fi = vis.findIndex(t => Number(t.id) === num);
  if (fi >= 0) for (const d of [-1, 1, 2]) if (vis[fi + d]) push(vis[fi + d]);
  return out;
}

/** Patch `.v5-tl-list` prompt groups in place by `data-v5-prompt-id` to prevent iOS scroll/flicker on polls. */
export function patchTimelineListInPlace(curCanvas, nxtCanvas, { keepDetails = true } = {}) {
  const curList = curCanvas?.querySelector?.('.v5-tl-list'), nxtList = nxtCanvas?.querySelector?.('.v5-tl-list');
  if (!curList || !nxtList || curCanvas.children?.length !== nxtCanvas.children?.length) return false;
  const curGrp = curList.closest?.('.v5-grp'), nxtGrp = nxtList.closest?.('.v5-grp');
  if (!curGrp || !nxtGrp || curGrp.children?.length !== nxtGrp.children?.length) return false;
  for (let i = 0; i < curCanvas.children.length; i++) {
    const a = curCanvas.children[i], b = nxtCanvas.children[i];
    if (a !== curGrp && a.outerHTML !== b?.outerHTML) return false;
  }
  for (let i = 0; i < curGrp.children.length; i++) {
    const a = curGrp.children[i], b = nxtGrp.children[i];
    if (a !== curList && a.outerHTML !== b?.outerHTML) return false;
  }
  const curOlder = curList.querySelector?.('.v5-load-older-wrap'), nxtOlder = nxtList.querySelector?.('.v5-load-older-wrap');
  if (curOlder && nxtOlder) { if (curOlder.innerHTML !== nxtOlder.innerHTML) curOlder.innerHTML = nxtOlder.innerHTML; }
  else if (!curOlder && nxtOlder) curList.insertBefore(nxtOlder.cloneNode(true), curList.firstChild || null);
  else if (curOlder && !nxtOlder) curOlder.remove();
  const curNodes = [...(curList.querySelectorAll?.('.v5-tl-group[data-v5-prompt-id]') || [])];
  const nxtNodes = [...(nxtList.querySelectorAll?.('.v5-tl-group[data-v5-prompt-id]') || [])];
  if (!curNodes.length && !nxtNodes.length) return false;
  const curById = new Map(curNodes.map(n => [n.getAttribute?.('data-v5-prompt-id') || n.dataset?.v5PromptId, n]));
  const nxtIds = new Set(nxtNodes.map(n => n.getAttribute?.('data-v5-prompt-id') || n.dataset?.v5PromptId));
  for (const [pid, node] of curById) if (!nxtIds.has(pid)) node.remove();
  let anchor = curList.querySelector?.('.v5-load-older-wrap')?.nextSibling || curList.firstChild || null;
  for (const nxtNode of nxtNodes) {
    const pid = nxtNode.getAttribute?.('data-v5-prompt-id') || nxtNode.dataset?.v5PromptId;
    const hit = pid ? curById.get(pid) : null;
    if (hit) {
      if (hit.className !== nxtNode.className) hit.className = nxtNode.className;
      if (hit.innerHTML !== nxtNode.innerHTML) {
        const openIdx = keepDetails && hit.querySelectorAll ? [...hit.querySelectorAll('details')].map((el, i) => (el.open ? i : -1)).filter(i => i >= 0) : [];
        hit.innerHTML = nxtNode.innerHTML;
        if (openIdx.length) { const nd = hit.querySelectorAll('details'); for (const i of openIdx) if (nd[i]) nd[i].open = true; }
      }
      if (hit !== anchor) curList.insertBefore(hit, anchor);
      anchor = hit.nextSibling;
    } else {
      const cloned = nxtNode.cloneNode(true);
      curList.insertBefore(cloned, anchor);
      anchor = cloned.nextSibling;
    }
  }
  return true;
}

const OUTBOX_MAX_ENTRIES = 50;
const OUTBOX_4XX_RE = /\b4(?:0[0-79]|1\d|2\d|3\d|4\d|5\d)\b/;
const OUTBOX_TRANSIENT_RE = /dropped|offline|network|failed to fetch|load failed|fetch|timeout|timed out|abort|econn|enotfound|etimedout|socket|unreachable|connection|refused|reset|unavailable|gateway|\b(?:5\d\d|408|429)\b/i;

export function isTransientOutboxError(err) {
  if (!err) return false;
  const st = Number(err.status || err.statusCode || 0);
  if (st >= 400 && st < 500 && st !== 408 && st !== 429) return false;
  if (st >= 500 || st === 408 || st === 429) return true;
  const msg = String(err?.message || err || '');
  if (/too large|cancelled|canceled|validation|invalid|required/i.test(msg)) return false;
  if (OUTBOX_4XX_RE.test(msg) && !/\b5\d\d\b/.test(msg)) return false;
  if (globalThis.navigator?.onLine === false) return true;
  return OUTBOX_TRANSIENT_RE.test(msg);
}

const normalizeOutboxEntry = raw => {
  if (!raw || typeof raw !== 'object') return null;
  const endpoint = String(raw.endpoint || '').trim();
  if (!endpoint) return null;
  const client_msg_id = String(raw.client_msg_id || raw.id || `ob-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`).trim();
  const id = String(raw.id || client_msg_id).trim();
  return {
    id,
    client_msg_id,
    scopeKey: String(raw.scopeKey || '').trim(),
    target: String(raw.target || 'session').trim(),
    endpoint,
    payload: raw.payload && typeof raw.payload === 'object' ? { ...raw.payload, client_msg_id } : { client_msg_id },
    text: String(raw.text || '').trim(),
    fu: raw.fu && Number(raw.fu.id) > 0 ? { id: Number(raw.fu.id), title: String(raw.fu.title || '').trim() } : null,
    at: Number(raw.at || 0) || Date.now(),
    attempts: Math.max(0, Number(raw.attempts || 0)),
    lastError: String(raw.lastError || '').trim(),
    ...(raw.projectSlug ? { projectSlug: String(raw.projectSlug) } : {}),
    ...(raw.repId ? { repId: Number(raw.repId) || 0 } : {}),
  };
};

/** Persistent FIFO local offline outbox backed by localStorage with serialized flush. */
export function createLocalOutbox({ storageKey = 'hive.outbox.v1', storage } = {}) {
  const store = () => (storage !== undefined ? storage : globalThis.localStorage);
  const readStored = () => {
    try {
      const raw = store()?.getItem?.(storageKey);
      if (!raw) return [];
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? parsed.map(normalizeOutboxEntry).filter(Boolean).slice(-OUTBOX_MAX_ENTRIES) : [];
    } catch { return []; }
  };
  let entries = readStored();
  let inFlight = null;
  const persist = () => { try { store()?.setItem?.(storageKey, JSON.stringify(entries)); } catch {} };
  const clone = e => ({ ...e, payload: { ...e.payload }, ...(e.fu ? { fu: { ...e.fu } } : {}) });
  const list = (scopeKey = '') => {
    const sk = String(scopeKey || '').trim();
    return (sk ? entries.filter(e => e.scopeKey === sk) : entries).map(clone);
  };
  const enqueue = raw => {
    const norm = normalizeOutboxEntry(raw);
    if (!norm) return null;
    const idx = entries.findIndex(e => e.id === norm.id || e.client_msg_id === norm.client_msg_id);
    if (idx >= 0) entries[idx] = { ...entries[idx], ...norm };
    else entries = [...entries, norm].slice(-OUTBOX_MAX_ENTRIES);
    persist();
    return clone(norm);
  };
  const remove = id => {
    const key = String(id || '').trim();
    if (!key) return false;
    const before = entries.length;
    entries = entries.filter(e => e.id !== key && e.client_msg_id !== key);
    if (entries.length !== before) { persist(); return true; }
    return false;
  };
  const markError = (id, msg) => {
    const key = String(id || '').trim();
    const hit = entries.find(e => e.id === key || e.client_msg_id === key);
    if (!hit) return null;
    hit.attempts = (Number(hit.attempts) || 0) + 1;
    hit.lastError = String(msg || 'Send failed').trim();
    persist();
    return clone(hit);
  };
  const flush = sendFn => {
    if (typeof sendFn !== 'function') return Promise.resolve({ sent: 0, attempted: 0, remaining: entries.length, error: '' });
    if (inFlight) return inFlight;
    inFlight = (async () => {
      let sent = 0, attempted = 0, error = '';
      const ids = entries.map(e => e.id);
      for (const id of ids) {
        const cur = entries.find(e => e.id === id);
        if (!cur) continue;
        attempted++;
        try {
          await sendFn(clone(cur));
          remove(cur.id);
          sent++;
        } catch (err) {
          error = String(err?.message || err || 'Send failed');
          if (err && err.drop === true) { remove(cur.id); continue; }
          markError(cur.id, error);
          break;
        }
      }
      return { sent, attempted, remaining: entries.length, error };
    })().finally(() => { inFlight = null; });
    return inFlight;
  };
  return { list, enqueue, remove, markError, flush };
}

export function hydrateOutboxPrompts(outbox, optimisticPromptsByScope) {
  if (!outbox || !optimisticPromptsByScope) return;
  for (const e of outbox.list()) {
    if (!e.scopeKey) continue;
    const list = optimisticPromptsByScope.get(e.scopeKey) || [];
    if (list.some(p => p.client_msg_id === e.client_msg_id)) continue;
    list.push({ id: `opt:${e.client_msg_id}`, client_msg_id: e.client_msg_id, at: e.at, text: e.text || e.payload?.text || e.payload?.prompt || '', who: 'owner', followup_task_id: e.fu?.id || 0, followup_task_title: e.fu?.title || '', attachments: [], tasks: [], replies: [], trace_summary: { has_trace: false }, _optimistic: true, _offlineQueued: true });
    optimisticPromptsByScope.set(e.scopeKey, list);
  }
}

export function decorateOutboxPromptsHtml(html, entries = [], esc = s => String(s ?? '')) {
  if (!html || !Array.isArray(entries) || !entries.length) return html;
  let out = html;
  for (const entry of entries) {
    const pid = `opt:${entry?.client_msg_id || ''}`;
    if (!entry?.client_msg_id || !out.includes(pid)) continue;
    const escId = esc(entry.id), escPid = pid.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const badge = `<span class="v5-tl-offline" role="status"><span>Queued offline — will retry</span><button type="button" class="v5-ghost-link" data-v5-outbox-retry="${escId}">Retry</button><button type="button" class="v5-ghost-link v5-tl-offline-drop" data-v5-outbox-drop="${escId}">Discard</button></span>`;
    out = out.replace(new RegExp(`(<article class="v5-tl-group[^"]*)"([^>]*data-v5-prompt-id="${escPid}"[^>]*>[\\s\\S]*?)<span class="v5-tl-sending">Sending…<\\/span>`), `$1 is-offline"$2${badge}`);
  }
  return out;
}

export function bindOutboxAutoFlush({ win = globalThis, doc = globalThis.document, onFlush } = {}) {
  if (typeof onFlush !== 'function') return;
  win?.addEventListener?.('online', onFlush);
  win?.addEventListener?.('pageshow', onFlush);
  win?.addEventListener?.('focus', onFlush);
  doc?.addEventListener?.('visibilitychange', () => { if (!doc.hidden) onFlush(); });
}

export async function flushOutboxEntries({ outbox, api, tick, optimisticPromptsByScope, timelineByScope, getScopeKey, onDelivered, onRender } = {}) {
  if (!outbox || typeof api !== 'function') return { sent: 0, attempted: 0, remaining: 0, error: '' };
  const res = await outbox.flush(async entry => {
    const r = await api(entry.endpoint, entry.payload, 'POST', { idempotent: true });
    const list = optimisticPromptsByScope?.get(entry.scopeKey);
    if (Array.isArray(list)) {
      if (getScopeKey?.() === entry.scopeKey) {
        const op = list.find(p => p.client_msg_id === entry.client_msg_id);
        if (op) op._offlineQueued = false;
      } else {
        const next = list.filter(p => p.client_msg_id !== entry.client_msg_id);
        if (next.length) optimisticPromptsByScope.set(entry.scopeKey, next);
        else optimisticPromptsByScope.delete(entry.scopeKey);
        timelineByScope?.delete?.(entry.scopeKey);
      }
    }
    return r;
  });
  if (res.sent > 0) { await tick?.(); await onDelivered?.(res); onRender?.(true); }
  else if (res.attempted > 0) onRender?.(true);
  return res;
}

export function createOutboxController({ storage, api, tick, optimisticPromptsByScope, timelineByScope, getScopeKey, onDelivered, onToast, onRender, win = globalThis, doc = globalThis.document } = {}) {
  const outbox = createLocalOutbox({ storage });
  hydrateOutboxPrompts(outbox, optimisticPromptsByScope);
  const flush = () => flushOutboxEntries({ outbox, api, tick, optimisticPromptsByScope, timelineByScope, getScopeKey, onDelivered, onRender });
  bindOutboxAutoFlush({ win, doc, onFlush: flush });
  const enqueuePrompt = (entry, optId = '') => {
    outbox.enqueue(entry);
    const op = optId ? (optimisticPromptsByScope.get(entry.scopeKey) || []).find(p => p.id === optId) : null;
    if (op) op._offlineQueued = true;
    else if (entry.scopeKey) hydrateOutboxPrompts(outbox, optimisticPromptsByScope);
    onToast?.({ title: 'Queued offline — will retry', detail: 'Saved locally and will send automatically when reconnected.' });
  };
  const discard = (id, dropOpt) => {
    const rm = outbox.list().find(x => x.id === id);
    outbox.remove(id);
    if (rm?.scopeKey) dropOpt?.(rm.scopeKey, `opt:${rm.client_msg_id}`, true);
  };
  const onMatched = op => { if (op?._offlineQueued) outbox.remove(op.client_msg_id); };
  const decorate = (html, scopeKey, esc) => decorateOutboxPromptsHtml(html, outbox.list(scopeKey), esc);
  return { outbox, list: sk => outbox.list(sk), flush, enqueuePrompt, discard, onMatched, decorate };
}
