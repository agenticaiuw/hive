// Dynamic right-sidebar tab state (Antigravity-style single empty New Tab launcher), per-scope persistence, and tab bar renderer.
import { fileTypeIconSvg, isSubOwnerWaiting, isSubWorking } from './calm-rail-v5-model.js';
import { parseFileLineTarget } from './trace-craft.js';

export const RP_TABS_KEY_PREFIX = 'hive.v5.rightPanelTabs.';
export const RP_VALID_KINDS = ['empty', 'files', 'file', 'subagents', 'subagent', 'browser', 'terminal'];
const ico = (b, sz = 15, sw = 2) => `<svg width="${sz}" height="${sz}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${b}</svg>`;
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
  const projectSlug = String(raw.projectSlug || '').trim();
  const def = { empty: 'New Tab', files: 'Files', subagents: 'Subagents', terminal: 'Terminal', browser: url ? shortHost(url) : 'Browser', file: fileBaseName(path), subagent: 'Subagent' }[kind];
  const title = String(raw.title || def).trim() || def;
  const fromNewTab = Boolean(raw.fromNewTab);
  return { id, kind, title, fullTitle: String(raw.fullTitle || path || url || title).trim(), closable: true, fromNewTab, ...(path ? { path } : {}), ...(subId ? { subId } : {}), ...(url ? { url } : {}), ...(projectSlug ? { projectSlug } : {}) };
}

export function loadPersistedRpTabs(scope, fallbackTab = '', projectSlug = '') {
  const cleanProj = String(projectSlug || '').trim().toLowerCase();
  try {
    const raw = globalThis.localStorage?.getItem?.(scopeStorageKey(scope));
    if (raw) {
      const p = JSON.parse(raw), seen = new Set();
      const ded = (Array.isArray(p?.tabs) ? p.tabs : []).map(normalizeRpTab).filter(t => t && (!cleanProj || !t.projectSlug || t.projectSlug.toLowerCase() === cleanProj) && !seen.has(t.id) && (seen.add(t.id), true));
      if (ded.length) return { tabs: ded, activeTabId: ded.some(t => t.id === p?.activeTabId) ? p.activeTabId : ded[0].id };
    }
  } catch {}
  const normFallback = fallbackTab === 'changes' ? 'files' : fallbackTab;
  if (normFallback && normFallback !== 'empty' && ['files', 'subagents', 'browser', 'terminal'].includes(normFallback)) {
    const t = normalizeRpTab({ id: normFallback, kind: normFallback, closable: true, ...(projectSlug ? { projectSlug } : {}) });
    return { tabs: [t], activeTabId: t.id };
  }
  const tabs = defaultRpTabs();
  return { tabs, activeTabId: tabs[0].id };
}

export function savePersistedRpTabs(scope, tabs, activeTabId) {
  try {
    const compact = (tabs || []).map(t => ({ id: t.id, kind: t.kind, title: t.title, closable: true, ...(t.fromNewTab ? { fromNewTab: true } : {}), ...(t.path ? { path: t.path } : {}), ...(t.subId ? { subId: t.subId } : {}), ...(t.url ? { url: t.url } : {}), ...(t.projectSlug ? { projectSlug: t.projectSlug } : {}) }));
    globalThis.localStorage?.setItem?.(scopeStorageKey(scope), JSON.stringify({ tabs: compact, activeTabId }));
  } catch {}
}

export function createDynamicTabsState(initialScope = 'global', initialTab = '') {
  let scope = String(initialScope || 'global').trim() || 'global', browserSeq = 1, emptySeq = 1, termSeq = 1;
  let { tabs, activeTabId } = loadPersistedRpTabs(scope, initialTab);
  const fileStates = new Map(), browserStates = new Map(), terminalStates = new Map();
  const mkFile = (path = '', line = null, lineEnd = null, viewMode = 'file', inlineDiff = '') => ({ path, project: '', loading: false, error: '', data: null, mode: line ? 'raw' : '', viewMode: viewMode === 'diff' ? 'diff' : 'file', diff: String(inlineDiff || ''), diffLoading: false, diffLoaded: Boolean(inlineDiff), copied: false, findOpen: false, findQuery: '', targetLine: line || null, targetLineEnd: lineEnd || null, jumpSeq: line ? 1 : 0, seq: 0 });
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
    const kind = String(spec.kind || '').trim(), fromNewTab = Boolean(spec.fromNewTab);
    if (!RP_VALID_KINDS.includes(kind)) return null;
    if (kind === 'empty') { let id = `empty:${++emptySeq}`; while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `empty:${++emptySeq}`; return { tab: normalizeRpTab({ id, kind: 'empty', title: 'New Tab', closable: true }), reuse: null }; }
    if (['files', 'subagents'].includes(kind)) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); if (ex) { ex.fromNewTab = fromNewTab; return { tab: ex, reuse: ex }; } return { tab: normalizeRpTab({ id: kind, kind, closable: true, fromNewTab }), reuse: null }; }
    if (kind === 'file') {
      const parsed = parseFileLineTarget(spec.path || ''), cleanPath = parsed.path, line = Number(spec.line || parsed.line || 0) || null, lineEnd = Number(spec.lineEnd || parsed.lineEnd || 0) || null, vMode = spec.viewMode === 'diff' ? 'diff' : 'file', inlDiff = String(spec.inlineDiff || spec.diff || '');
      if (!cleanPath) return buildSpecTab({ kind: 'files', fromNewTab }, excludeId);
      const id = `file:${cleanPath}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; ex.fromNewTab = fromNewTab; const st = fileStates.get(id) || (fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)), fileStates.get(id)); if (spec.viewMode) st.viewMode = vMode; if (inlDiff) { st.diff = inlDiff; st.diffLoaded = true; st.diffLoading = false; } if (line) { st.targetLine = line; st.targetLineEnd = lineEnd; st.mode = 'raw'; st.jumpSeq = (st.jumpSeq || 0) + 1; } return { tab: ex, reuse: ex }; }
      const tab = normalizeRpTab({ id, kind: 'file', path: cleanPath, title: spec.title || fileBaseName(cleanPath), fullTitle: cleanPath, ...(spec.projectSlug ? { projectSlug: spec.projectSlug } : {}), closable: true, fromNewTab });
      fileStates.set(id, mkFile(cleanPath, line, lineEnd, vMode, inlDiff)); return { tab, reuse: null };
    }
    if (kind === 'subagent') {
      const subId = String(spec.subId || '').trim(); if (!subId) return buildSpecTab({ kind: 'subagents', fromNewTab }, excludeId);
      const id = `subagent:${subId}`, ex = tabs.find(t => t.id === id && t.id !== excludeId);
      if (ex) { if (spec.title) ex.title = spec.title; ex.fromNewTab = fromNewTab; return { tab: ex, reuse: ex }; }
      return { tab: normalizeRpTab({ id, kind: 'subagent', subId, title: spec.title || 'Subagent', fullTitle: spec.title || subId, ...(spec.projectSlug ? { projectSlug: spec.projectSlug } : {}), closable: true, fromNewTab }), reuse: null };
    }
    const isTerm = kind === 'terminal', stMap = isTerm ? terminalStates : browserStates;
    if (!spec.forceNew) { const ex = tabs.find(t => t.kind === kind && t.id !== excludeId); if (ex) { ex.fromNewTab = fromNewTab; if (!stMap.has(ex.id)) stMap.set(ex.id, isTerm ? mkTerminal() : mkBrowser(ex.url)); return { tab: ex, reuse: ex }; } }
    let id = tabs.some(t => t.id === kind && t.id !== excludeId) ? `${kind}-${isTerm ? ++termSeq : ++browserSeq}` : kind;
    while (tabs.some(t => t.id === id && t.id !== excludeId)) id = `${kind}-${isTerm ? ++termSeq : ++browserSeq}`;
    const url = isTerm ? '' : String(spec.url || '').trim(), tab = normalizeRpTab({ id, kind, ...(url ? { url } : {}), title: spec.title || (isTerm ? 'Terminal' : (url ? shortHost(url) : 'Browser')), closable: true, fromNewTab });
    stMap.set(id, isTerm ? mkTerminal() : mkBrowser(url)); return { tab, reuse: null };
  };
  const openEmptyTab = () => { const ex = tabs.find(t => t.kind === 'empty'); if (ex) { activeTabId = ex.id; persist(); return ex; } const built = buildSpecTab({ kind: 'empty' }); tabs = [...tabs, built.tab]; activeTabId = built.tab.id; persist(); return built.tab; };
  const returnTabToNewTab = tabId => {
    const idx = tabs.findIndex(t => t.id === tabId); if (idx < 0) return null;
    const built = buildSpecTab({ kind: 'empty' }, tabId); if (!built) return null;
    fileStates.delete(tabId); browserStates.delete(tabId); terminalStates.delete(tabId);
    const next = [...tabs]; next[idx] = built.tab; tabs = next; activeTabId = built.tab.id; persist(); return built.tab;
  };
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
  const switchScope = (nextScope, projectSlug = '') => { const n = String(nextScope || 'global').trim() || 'global'; if (n === scope) return false; persist(); scope = n; const l = loadPersistedRpTabs(scope, '', projectSlug); tabs = l.tabs; activeTabId = l.activeTabId; hydrate(); return true; };
  const updateTabMeta = (tabId, patch = {}) => { const t = tabs.find(x => x.id === tabId); if (!t) return; if (patch.title) t.title = String(patch.title).trim(); if (patch.fullTitle) t.fullTitle = String(patch.fullTitle).trim(); if (patch.url !== undefined) { t.url = String(patch.url || '').trim(); if (t.kind === 'browser' && t.url && !patch.title) t.title = shortHost(t.url); } persist(); };
  return {
    getScope: () => scope, getTabs: () => tabs.map(t => ({ ...t })), getActiveTabId: () => activeTabId, getActiveTab,
    isAddMenuOpen: () => false, setAddMenuOpen: () => {},
    getFileState: id => (fileStates.has(id) ? fileStates.get(id) : (fileStates.set(id, mkFile(tabs.find(t => t.id === id)?.path)), fileStates.get(id))),
    getBrowserState: id => (browserStates.has(id) ? browserStates.get(id) : (browserStates.set(id, mkBrowser(tabs.find(t => t.id === id)?.url)), browserStates.get(id))),
    getTerminalState: id => (terminalStates.has(id) ? terminalStates.get(id) : (terminalStates.set(id, mkTerminal()), terminalStates.get(id))),
    openEmptyTab, returnTabToNewTab, replaceTab, addTab, closeTab, activateTab, switchScope, updateTabMeta, persist,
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
  const tabHtml = list.map(t => {
    const isOn = t.id === curId;
    let label = t.title, lead = '';
    if (t.kind === 'subagents') {
      label = ownerWait > 0 ? `Subagents (${ownerWait} waiting)` : (runningCnt > 0 ? `Subagents (${runningCnt})` : 'Subagents');
      if (ownerWait > 0) lead = '<span class="v5-dot cobalt" aria-hidden="true"></span>';
    }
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

/** Per-project cursor pagination for older completed tasks. */
export function createOlderDoneController({ api, onRender } = {}) {
  const tasksByProject = new Map(), loading = new Set(), hasMoreByProject = new Map(), nextBeforeByProject = new Map(), nextBeforeIdByProject = new Map(), totalByProject = new Map(), byId = new Map();
  let mergedSrc = null, mergedVal = null, rev = 0, mergedRev = -1;
  const keyOf = slug => String(slug || '').trim().toLowerCase();
  const getTasks = slug => tasksByProject.get(keyOf(slug)) || [];
  const getTaskById = id => byId.get(Number(id) || 0) || null;
  const mergeState = state => {
    if (!state || !byId.size) return state;
    if (mergedSrc === state && mergedRev === rev) return mergedVal;
    const base = Array.isArray(state.tasks) ? state.tasks : [], seen = new Set(base.map(t => Number(t?.id || 0)).filter(Boolean)), extras = [];
    for (const t of byId.values()) { const tid = Number(t?.id || 0); if (tid > 0 && !seen.has(tid)) { seen.add(tid); extras.push(t); } }
    mergedSrc = state; mergedRev = rev; mergedVal = extras.length ? { ...state, tasks: [...base, ...extras] } : state;
    return mergedVal;
  };
  const getFooterMeta = (slug, state, loadedDoneCount) => {
    const k = keyOf(slug); if (!k) return null;
    const projMeta = (state?.projects || []).find(p => keyOf(p?.slug) === k);
    const totalDone = Math.max(Number(projMeta?.done_count || 0), Number(totalByProject.get(k) || 0));
    const explicitMore = hasMoreByProject.has(k) ? hasMoreByProject.get(k) : null;
    const canLoad = explicitMore === true || (explicitMore !== false && totalDone > loadedDoneCount);
    return canLoad ? { slug: projMeta?.slug || slug, loading: loading.has(k), remaining: Math.max(0, totalDone - loadedDoneCount) } : null;
  };
  const loadMore = async (slug, currentDoneTasks = [], { limit = 30 } = {}) => {
    const rawSlug = String(slug || '').trim(), k = keyOf(rawSlug);
    if (!k || loading.has(k) || typeof api !== 'function') return false;
    let before = Number(nextBeforeByProject.get(k) || 0), beforeId = Number(nextBeforeIdByProject.get(k) || 0);
    for (const t of [...(currentDoneTasks || []), ...getTasks(k)]) {
      const ts = Number(t?.updated || t?.at || 0), tid = Number(t?.id || 0);
      if (ts > 0 && (!before || ts < before || (ts === before && tid > 0 && (!beforeId || tid < beforeId)))) { before = ts; beforeId = tid; }
    }
    loading.add(k); onRender?.(true);
    try {
      const qs = new URLSearchParams({ limit: String(limit) });
      if (before > 0) qs.set('before_updated', String(before));
      if (beforeId > 0) qs.set('before_id', String(beforeId));
      const r = await api(`/api/projects/${encodeURIComponent(rawSlug)}/done?${qs.toString()}`);
      const incoming = Array.isArray(r?.tasks) ? r.tasks : [];
      const cur = tasksByProject.get(k) || [], idxById = new Map(cur.map((t, i) => [Number(t?.id || 0), i])), next = [...cur];
      for (const t of incoming) {
        const tid = Number(t?.id || 0); if (!(tid > 0)) continue;
        byId.set(tid, t);
        if (idxById.has(tid)) next[idxById.get(tid)] = t; else { idxById.set(tid, next.length); next.push(t); }
      }
      tasksByProject.set(k, next);
      hasMoreByProject.set(k, Boolean(r?.has_more));
      if (Number(r?.next_before_updated || 0) > 0) nextBeforeByProject.set(k, Number(r.next_before_updated));
      if (Number(r?.next_before_id || 0) > 0) nextBeforeIdByProject.set(k, Number(r.next_before_id));
      if (Number(r?.total_done || 0) > 0) totalByProject.set(k, Number(r.total_done));
      rev++; return incoming.length > 0;
    } catch { return false; }
    finally { loading.delete(k); onRender?.(true); }
  };
  return { getTasks, getTaskById, mergeState, getFooterMeta, loadMore, isLoading: slug => loading.has(keyOf(slug)) };
}

export function decorateOlderDoneHtml(html, meta, esc = s => String(s ?? '')) {
  if (!html || !meta) return html;
  const lbl = meta.loading
    ? '<i class="spin" aria-hidden="true" style="margin-right:6px"></i>Loading older completed tasks…'
    : esc(meta.remaining > 0 ? `Show older completed tasks (${meta.remaining} more)` : 'Load older completed tasks');
  const btn = `<button type="button" class="v5-srow v5-older-done-btn" data-v5-load-older-done="${esc(meta.slug)}"${meta.loading ? ' disabled aria-busy="true"' : ''} style="justify-content:center;color:var(--muted);font-size:var(--t-meta);font-weight:500">${lbl}</button>`;
  return html.replace(/(<section class="v5-grp"><div class="v5-flat-list">[\s\S]*?)(<\/div><\/section>)/, `$1${btn}$2`);
}

export function isTouchMobileDevice(win = globalThis) {
  if (!win) return false;
  if (win.matchMedia?.('(pointer: coarse)')?.matches) return true;
  return Boolean((('ontouchstart' in win) || (win.navigator?.maxTouchPoints || 0) > 0) && (Number(win.innerWidth) || 0) <= 900);
}
export const isComposerInputEl = el => Boolean(el && (el.tagName === 'TEXTAREA' || el.classList?.contains?.('v5-comp-editor') || el.isContentEditable || el.getAttribute?.('contenteditable') === 'true'));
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
export const decorateAttChipHtml = (html, item, idx, target, esc) => {
  if (!item || (!item.preview && item.uploadState !== 'uploading' && item.uploadState !== 'error')) return html;
  const tAttr = target !== 'session' ? ` data-v5-att-target="${esc(target)}"` : '', thumb = item.preview ? `<img class="v5-att-thumb" src="${esc(item.preview)}" alt="">` : '';
  const pctTxt = typeof item.progress === 'number' ? `Uploading ${item.progress}%` : 'Uploading…';
  const prog = item.uploadState === 'uploading' ? `<span class="v5-att-prog" role="status"><span class="v5-att-bar"><i style="width:${typeof item.progress === 'number' ? item.progress : 35}%"></i></span><span>${esc(pctTxt)}</span></span>` : (item.uploadState === 'error' ? `<span class="v5-att-err">Failed</span><button type="button" class="v5-att-retry" data-v5-att-retry="${idx}"${tAttr}>Retry</button>` : '');
  const cls = item.uploadState === 'uploading' ? ' v5-att-chip is-uploading' : (item.uploadState === 'error' ? ' v5-att-chip is-upload-err' : ' v5-att-chip');
  return html.replace(/^(<span class="[^"]*)/, `$1${cls}`).replace('>', `>${thumb}`).replace('<button type="button" class="att-x"', `${prog}<button type="button" class="att-x"`);
};
